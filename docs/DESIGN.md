# Design

Architecture and the reasons behind it. User-facing behavior is in
[SPEC.md](SPEC.md); the wire format is in [PROTOCOL.md](PROTOCOL.md).

## Problem

`polkitd` owns policy and temporary authorizations. When an authorization needs
authentication, it calls an agent already registered for the session; it does
not launch a dialog, and the PAM conversation spans several messages.

```
polkitd ──BeginAuthentication──▶ agent ──▶ polkit-agent-helper-1 ──▶ PAM
   ▲                                  │
   └──── AuthenticationAgentResponse2 │ cookie and PAM state
                                      ▼
                                frontend for the dialog
```

An agent therefore has to stay resident and keep state across a multi-turn
conversation. The design question is where that state lives and how much UI the
agent contains.

## Goals and invariants

- One resident agent per login session, available before any editor or shell
  starts; a second daemon does not take over.
- D-Bus registration, the cookie, the helper conversation, retries and
  cancellation in one process, running as the session user.
- Replaceable frontends with no frontend-specific code in the daemon; the
  frontend protocol is versioned.
- A protocol small enough for a shell, editor or small program to implement.
- An empty response, a wrong password, a failed conversation and a cancelled
  dialog stay distinct.
- The cookie never leaves the daemon; a frontend never talks to polkitd or the
  helper; passwords are not cached.

The daemon is not a policy engine, a replacement for `polkitd`, a GUI toolkit,
a password manager or a general-purpose IPC service.

## Architecture

| Layer | Owns |
| --- | --- |
| polkitd | policy, temporary authorizations, cookie issuance |
| polkit-agentd | session registration, cookie, helper/PAM state, retry and cancellation |
| frontend | rendering request metadata, collecting identity and responses |
| helper | PAM conversation and privileged credential verification |

The daemon is the boundary between a frontend and authentication state. A
frontend never receives the cookie, never calls the helper and never registers
with polkitd, so the security surface stays the same as frontends are added.

## Decisions

| Decision | Why | Tradeoff |
| --- | --- | --- |
| Separate daemon and frontend | The session has an agent before any UI starts, and frontends can be replaced | A frontend is required; the daemon alone cannot authenticate |
| Rust with `zbus` | Typed D-Bus service and `Cancelled`/`Failed` mapping without a `libdbus` FFI layer | Requires a Rust toolchain |
| JSON Lines over a Unix socket | Frontends in Neovim, a shell or a small program need no schema compiler; traffic stays local | Custom framing; base64 for secrets |
| One frontend process per request | A dedicated window, no state shared between requests, isolated history | Process startup on every prompt |
| Socket-activated helper first | Avoids a setuid helper where the distribution provides the socket | The spawned helper fallback remains |
| Opt-in `mlockall` | Keeps passwords out of swap when the limit permits | Needs a raised hard `RLIMIT_MEMLOCK`; off by default |

The alternative to the split is to put the whole agent inside one UI, for
example inside `polkit.nvim`. That makes the session depend on that UI being
started and gives the editor responsibility for D-Bus registration, the cookie,
PAM and retries. Existing agents such as `polkit-gnome` and `hyprpolkitagent`
bundle the backend with their own UI, so reusing one would require embedding or
reimplementing that UI.

Requests are serialized, so concurrency is not a design pressure. The D-Bus
ecosystem and a compiler-checked state machine drove the choice of Rust. The
agent interface has two methods, so exporting it directly is smaller than
adopting `libpolkit-agent-1` and its GObject stack.

Zig's ecosystem has no D-Bus library comparable to `zbus`, and the polkit agent
library is a GObject abstract class, so Zig would need manual `GTypeInfo` and
vtable work or a C shim. C with `libpolkit-agent-1` would suit that approach,
but it gives up Rust's memory safety and error handling.

A private D-Bus connection for the frontend would add an object model and
another connection to manage without removing the need for a local permission
check.
Protobuf would pull generated code into every frontend. JSON is less compact,
but the messages are small, and new message types can be added without changing
existing fields. A frontend sends `hello` with the protocol version it
implements; the daemon rejects versions it does not support.

Secrets are base64 because JSON strings cannot carry arbitrary bytes; socket
permissions, the peer-uid check and zeroization protect them. The base64
response is a `Zeroizing<String>`, and the protocol line buffer is zeroized on
drop.

`security.lock_memory` optionally calls `mlockall(MCL_CURRENT | MCL_FUTURE)`.
Process-wide locking is off by default because a session user cannot raise the
hard `RLIMIT_MEMLOCK` from a user unit, and `MCL_FUTURE` with a limit that is
too small can make later allocations fail. When the hard limit has been raised
before the session starts, the option keeps password pages out of swap.

The helper uses socket activation when available and a spawned helper otherwise.
An explicit `helper.socket` is used as given, with no fallback to the binary, so
tests and unusual installations stay predictable.

Session startup is the supported default because it inherits the session
environment. A systemd user service is convenient but not always in the logind
session scope; the daemon can fall back to logind `GetSessionByPID`, and
`--session-id` covers the remaining cases.

Cancellation, authentication failure and infrastructure failure stay distinct.
Cancelling returns `org.freedesktop.PolicyKit1.Error.Cancelled`; exhausting the
attempts returns an empty D-Bus success, so polkitd reports the request as not
authorized; a frontend or helper startup failure returns a D-Bus error.

A frontend disconnect counts as cancellation, and an empty response is neither
a cancellation nor a failure. The user-visible results are in
[SPEC.md](SPEC.md#results); the wire details are in [PROTOCOL.md](PROTOCOL.md).

## Boundaries

The state machine in `agent` is independent of the frontend transport. `ipc`
and `ui` handle the socket and the frontend process, `helper` adapts the PAM
line protocol, and `dbus` and `session` handle the system environment. Frontend
implementations live outside this repository and depend only on the protocol.

## Direction

### Target shape

The daemon should become a stable session service with a versioned protocol and
interchangeable frontends:

```
polkitd ──▶ polkit-agentd ──▶ protocol
                                  ├── per-request frontend
                                  └── persistent frontend
```

A frontend should gain new behavior by implementing a newer protocol version,
without importing daemon internals.

### Roadmap

1. Current: per-request frontends, complete D-Bus and helper flow.
2. Persistent frontend mode through `hello.mode`, including lifetime and
   reconnect behavior.
3. Identity changes after the first prompt, plus richer action metadata.
4. Distribution packaging and release artifacts, with a unit that does not
   assume a per-user `~/.local/bin` path.
5. More frontends, especially ones that fit a compositor or desktop shell.

Items 2–4 are still open in their details: how a persistent frontend reconnects
after a crash or daemon restart, what the UI shows when identity changes, where
action descriptions come from, and how packages handle a session-scoped user
unit.
