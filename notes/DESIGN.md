# Design notes

This document records the decisions that produced the split between
`polkit-agentd` and `polkit.nvim`.

## The roles polkit actually has

```
polkitd (system authority daemon)
   │  policy, temporary authorizations
   │  BeginAuthentication is a D-Bus call pushed to a registered agent
   ▼
authentication agent (per login session)
   │  resident, owns a D-Bus object, displays UI, runs the PAM conversation
   │  through polkit-agent-helper-1
   ▼
polkit-agent-helper-1 (PAM helper)
      setuid or socket-activated; verifies credentials and calls
      AuthenticationAgentResponse2
```

`polkitd` never launches a UI. It only calls a D-Bus object that is already
registered. `polkit-gnome`, `hyprpolkitagent` and `pkttyagent` are all agents;
they are not part of `polkitd`. An agent must therefore be resident. It does
not have to be a system daemon: a normal user process with a D-Bus connection
is enough.

The original idea was to put the whole agent inside `polkit.nvim`. That works,
but it makes the editor process responsible for D-Bus registration, the helper
conversation, retries and cancellation. It also means the session has no agent
until the first nvim instance registers. Splitting the agent backend from the
UI gives the same shape as greetd: one daemon with a stable IPC protocol, and
several frontends.

## Project split

| project | role |
| --- | --- |
| `polkit-agentd` | per-session agent daemon: D-Bus registration, helper/PAM, queue, retries, cancellation |
| `polkit.nvim` | reference UI frontend: render the request, collect identity/password, send responses |

The daemon is a user session service. It is started from the session's startup
mechanism or a systemd user unit and must be in the logind session so that
`RegisterAuthenticationAgent` with a `unix-session` subject is accepted. It
must not run as root.

## Decisions

### Daemon name

`polkitd` is already the polkit authority daemon (`/usr/lib/polkit-1/polkitd`,
`org.freedesktop.PolicyKit1`). The new project is called `polkit-agentd`. It is
an authentication agent daemon, not an authority.

### Language and libraries

Rust with `zbus`.

Reasons:

- `zbus` implements the D-Bus service side, message encoding and object export
  in pure Rust. No `libdbus` FFI and no `unsafe` are required.
- A custom `zbus::DBusError` maps directly to
  `org.freedesktop.PolicyKit1.Error.Cancelled`.
- `serde`/`serde_json`, `tokio` and `zeroize` cover the IPC, socket and secret
  handling needs.
- Rust's fearless concurrency is not the reason. The daemon serializes
  requests and can run on a current-thread runtime. The reason is the D-Bus
  ecosystem and the type-safe state machine.

Zig was considered. Its C interop is good for plain C APIs such as
`libdbus-1`, but the polkit agent library (`libpolkit-agent-1`) is a GObject
abstract class; subclassing it from Zig requires manual `GTypeInfo` and vtable
construction. Zig 0.17 has a capable `std.Io` (async/await, io_uring, Unix
sockets), but it has no D-Bus library. A Zig implementation would either bind
`libdbus-1` and reimplement the agent, or maintain a C shim for the GObject
listener. C + `libpolkit-agent-1` would be more natural than Zig for the
GObject route, but it gives up Rust's memory safety and error handling.

### UI protocol

JSON Lines over a Unix stream socket, version 1. Secrets are base64 strings.
The protocol is documented in `docs/protocol.md`.

Reasons:

- JSON is easy for nvim (`vim.json`), quickshell and DMS.
- Base64 is needed because JSON cannot carry arbitrary bytes; it is encoding,
  not protection.
- The daemon owns the cookie, PAM state, retries and cancellation. A frontend
  is a renderer plus an input loop.

### UI lifecycle

The daemon starts a UI process for each request. The default command is
`polkit-nvim-ui`, the launcher of the reference frontend. The launcher starts
nvim with the user's configuration, prepends the frontend repository to
`runtimepath`, and calls `require("polkit").run()`. The configured command is
responsible for giving the UI a window; because the reference frontend runs
Neovim, that means a terminal or another wrapper. This matches the `git commit`
editor pattern: the request gets a dedicated nvim window with the relevant
context, and the user's editor is not blocked. The protocol reserves
`hello.mode` for persistent frontends, but v1 implements per-request only.

### Password input

The nvim UI shows the request in a scratch buffer and reads each response on
an input line in that buffer. The UI stays in normal mode; `i` enters insert
mode on the input line and `Esc` returns to normal mode. Typed characters are
intercepted with `InsertCharPre`, so the buffer only receives the prompt and
the masked display. The input distinguishes:

- `Enter` with no characters: a valid empty response;
- `q` or `Esc` in normal mode: cancel.

This is why the UI does not use `vim.fn.inputsecret()`, which returns an empty
string for both.

### Retries and caching

Match `polkit-gnome`:

- at most 3 attempts;
- a new helper connection for every attempt;
- no password cache;
- cancellation stops immediately and does not count as a retry;
- a wrong password counts toward the PAM failure tally. The UI shows
  `attempt N/3` so the user knows retries are not free.

The daemon replies to `BeginAuthentication` with an empty success after 3
failures, matching polkit-gnome; polkitd then reports the request as not
authorized. User cancellation returns
`org.freedesktop.PolicyKit1.Error.Cancelled`.

### Request context

`polkitd` adds `polkit.caller-pid` and `polkit.subject-pid` to the details
dictionary. The daemon reads `/proc/<pid>/cmdline`, `exe`, `cwd` and the parent
chain, and sends the result as `caller`/`subject` objects. This keeps frontends
simple and lets the UI show what is asking for privileges.

### Helper compatibility

Two backends:

1. `/run/polkit/agent-helper.socket` when it exists (socket-activated helper,
   no setuid);
2. spawning `polkit-agent-helper-1 <user>` with the cookie on stdin when the
   socket is absent (the classic setuid helper).

The socket is preferred. The spawn fallback keeps the daemon usable on systems
without socket activation. The cookie is never placed in argv or the
environment.

### Session and startup

The daemon registers a `unix-session` subject. Session id resolution:

1. `$XDG_SESSION_ID`;
2. logind `GetSessionByPID` + the session `Id` property;
3. fail with a clear error.

v0.1 is started from the session's startup mechanism. A systemd user unit is
included, but a user service may not be in the session scope; the session
startup path is the supported default.

### Security boundaries

- The daemon never receives or stores the polkit cookie from a frontend; polkitd
  gives it directly to the daemon in `BeginAuthentication`.
- The UI socket is mode `0600` in a `0700` directory and checks peer uid.
- Passwords are base64 over the local socket, decoded into `Zeroizing<Vec<u8>>`,
  written to the helper, and dropped.
- No password, cookie or `respond` value is logged.
- The daemon runs as the user and refuses uid 0.
- The system bus policy already limits who can call the agent object; the
  daemon does not add a second policy layer.
- The daemon does not kill or replace `polkit-gnome`; the user removes the old
  agent's startup entry.

### Failure semantics

- UI fails to start or connect: request ends with `error`; D-Bus error.
- Helper socket/binary unavailable: request ends with `error`.
- UI disconnects or exits: treated as cancellation.
- polkitd sends `CancelAuthentication`: the daemon cancels the helper and the
  UI.
- Daemon shutdown: pending requests are cancelled and the agent is unregistered.
- Registration conflict ("an authentication agent already exists"): log and
  retry every 30 seconds. The user must stop the old agent.

## Repository layout

```
polkit-agentd/
  src/
    main.rs        CLI, config, startup, registration loop, shutdown
    lib.rs         module exports
    config.rs      TOML config and defaults
    session.rs     session id, locale, uid/username
    dbus.rs        system bus, agent registration, object export
    agent.rs       D-Bus interface, queue, state machine
    helper.rs      helper socket/spawn and PAM line protocol
    ipc.rs         UI socket, JSON framing, protocol types
    ui.rs          UI process spawn and connection lifecycle
    proc.rs        /proc enrichment
    log.rs         small leveled logger
    error.rs       errors and custom D-Bus errors
  docs/protocol.md
  systemd/polkit-agentd.service
  tests/
```

```
polkit.nvim/
  lua/polkit/ui/client.lua    socket loop and input
  lua/polkit/ui/render.lua    scratch buffer rendering
  lua/polkit/ui/protocol.lua  JSON/base64 helpers
  plugin/polkit.lua           :PolkitUI
  bin/polkit-nvim-ui          launcher used by the daemon
  tests/run.lua
```

## Phases

1. Skeleton + protocol.
2. D-Bus registration + UI socket + fake UI.
3. Helper + retry/cancel state machine.
4. nvim UI.
5. Real polkit integration.
6. Packaging and docs.

## Known limitations

- `inputsecret`-style input is not used; the custom input loop is intentionally
  small and may not handle every exotic terminal key sequence.
- v1 does not support persistent UI connections or changing identity after the
  first prompt.
- The daemon does not cache passwords or action descriptions.
- A user service may need `--session-id` when started outside a logind session.
- The helper spawn fallback depends on a setuid helper; socket activation is
  the preferred path.
