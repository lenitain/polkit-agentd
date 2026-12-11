# Design

This document records the architecture and the reasons behind it. User-facing
behavior is in [SPEC.md](SPEC.md); the wire format is in
[PROTOCOL.md](PROTOCOL.md).

## Problem

`polkitd` owns policy and temporary authorizations. When authorization needs
authentication, it calls an agent that is already registered for the session.
It does not launch a dialog, and PAM state spans several messages.

```
polkitd ──BeginAuthentication──▶ agent ──▶ polkit-agent-helper-1 ──▶ PAM
   ▲                                  │
   └──── AuthenticationAgentResponse2 │ cookie and PAM state
                                      ▼
                                frontend for the dialog
```

An agent therefore has to be resident and has to keep state across a multi-turn
conversation. The design question is where that resident state lives and how
much UI it contains.

## Goals

- One resident agent per login session, available before any editor or shell
  starts.
- D-Bus registration, the polkit cookie, the helper conversation, retries and
  cancellation in one process.
- Replaceable frontends; no frontend-specific code in the daemon.
- A protocol small enough for a shell, editor or small program to implement.
- A clear difference between an empty response, a wrong password, a failed
  conversation and a cancelled dialog.
- Session-user operation, never root, and no password cache.

The daemon is not a policy engine, a replacement for `polkitd`, a GUI toolkit,
a password manager or a general-purpose IPC service.

## Architecture

```
one login session
  └── one polkit-agentd
        ├── D-Bus registration, cookie and queue
        ├── polkit-agent-helper-1 conversation
        └── UI protocol
              ├── polkit.nvim
              ├── a desktop shell widget
              └── another frontend
```

| Layer         | Owns                                                                   |
| ------------- | ---------------------------------------------------------------------- |
| polkitd       | policy, temporary authorizations, cookie issuance                      |
| polkit-agentd | session registration, cookie, helper/PAM state, retry and cancellation |
| frontend      | rendering request metadata, collecting identity and responses          |
| helper        | PAM conversation and privileged credential verification                |

The daemon is the boundary between a frontend and authentication state. A
frontend never receives the cookie, never calls the helper and never registers
with polkitd, so the security surface does not grow with the number of
frontends.

## Decisions

| Decision                         | Why                                                                                          | Tradeoff                                                     |
| -------------------------------- | -------------------------------------------------------------------------------------------- | ------------------------------------------------------------ |
| Separate daemon and frontend     | The session gets an agent before any UI starts; frontends can be replaced                    | A frontend is required; the daemon alone cannot authenticate |
| Rust with `zbus`                 | D-Bus service side and typed `Cancelled`/`Failed` mapping without a `libdbus` FFI layer      | Rust toolchain                                               |
| JSON Lines over a Unix socket    | Frontends in Neovim, a shell or a small program need no schema compiler; traffic stays local | Custom framing; base64 for secrets                           |
| One frontend process per request | Dedicated window, no state shared between requests, per-request history isolation            | Process startup for every prompt                             |
| Socket-activated helper first    | Avoids a setuid helper when the distribution provides the socket                             | The spawn fallback remains for other systems                 |
| Opt-in `mlockall`                | Keeps passwords out of swap when the system limit permits                                    | Needs a raised hard `RLIMIT_MEMLOCK`; off by default          |

The alternative to the split is to put the whole agent inside one UI, for
example inside `polkit.nvim`. That makes the session depend on that UI being
started and gives the editor responsibility for D-Bus registration, the cookie,
PAM and retries. Existing agents such as `polkit-gnome` and `hyprpolkitagent`
bundle the backend with their own UI, so reusing one would mean embedding or
reimplementing that UI.

Requests are serialized, so concurrency is not a design pressure. The D-Bus
ecosystem and a compiler-checked state machine drove the language choice. The
agent interface has two methods, so exporting it directly is smaller than
adopting `libpolkit-agent-1` and its GObject stack.

Zig was considered. It has good C interop but no D-Bus library; the polkit agent
library is a GObject abstract class, so Zig would need manual `GTypeInfo` and
vtable work or a C shim. C with `libpolkit-agent-1` fits that route better but
gives up Rust's memory safety and error handling.

A private D-Bus connection for the frontend was rejected because it adds an
object model and a connection to manage without removing the need for a local
permission check. Protobuf would pull generated code into every frontend. JSON
is less compact, but the messages are small.

The protocol is versioned. A frontend sends `hello` with the version it
implements; the daemon rejects a version it does not support. New message types
can be added without changing existing fields. Secrets are base64 because JSON
strings cannot carry arbitrary bytes; socket permissions, the peer-uid check
and zeroization provide the protection. The base64 response is a
`Zeroizing<String>` and the protocol line buffer is zeroized on drop.

`security.lock_memory` optionally calls `mlockall(MCL_CURRENT | MCL_FUTURE)`.
Process-wide locking is off by default because a session user cannot raise the
hard `RLIMIT_MEMLOCK` from a user unit, and `MCL_FUTURE` with a limit that is
too small can make later allocations fail. When the hard limit has been raised
before the session starts, enabling the option keeps password pages out of
swap.

The helper uses socket activation when available and a spawned helper
otherwise. An explicit `helper.socket` is used exactly, with no silent
fallback, so tests and unusual installations stay predictable.

Session startup is the supported default because it inherits the session
environment. A systemd user service is convenient but not always in the logind
session scope; the daemon can fall back to logind `GetSessionByPID`, and
`--session-id` covers the remaining cases.

Cancellation is not a failed password, and an empty response is not a
cancellation. A frontend disconnect is treated as cancellation. After the final
failed attempt the daemon returns an empty D-Bus success, so polkitd reports
the request as not authorized; user cancellation returns
`org.freedesktop.PolicyKit1.Error.Cancelled`. A frontend or helper startup
failure returns a D-Bus error. The user-visible results are in
[SPEC.md](SPEC.md#results-you-may-see); the wire details are in
[PROTOCOL.md](PROTOCOL.md).

## Boundaries

The state machine in `agent` is independent of the frontend transport. `ipc`
and `ui` handle the socket and frontend process; `helper` adapts the PAM line
protocol; `dbus` and `session` handle the system environment. Frontend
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

### Invariants

- The cookie never leaves the daemon.
- A frontend never talks to polkitd or the helper.
- One agent owns a session; a second daemon does not take over.
- Passwords are not cached.
- Cancellation, authentication failure and infrastructure failure stay
  distinct.
- The frontend protocol is versioned.

### Open questions

- How a persistent frontend reconnects after a crash or a daemon restart.
- Whether identity can change after the first prompt, and what the UI shows.
- Where action descriptions come from and how they are localized.
- How distribution packages should handle the session-scoped user unit.

## Limits

The implementation is per-request only, serializes requests, fixes the identity
after selection and does not fetch action descriptions. The helper spawn
fallback depends on a setuid helper installed by the distribution. Memory
locking is opt-in; without a raised hard `RLIMIT_MEMLOCK`, password pages may
be swapped. The full list is in [SPEC.md](SPEC.md#limits).
