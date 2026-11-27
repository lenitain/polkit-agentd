# polkit-agentd

A pluggable polkit authentication agent daemon.

`polkit-agentd` is the resident half of a polkit authentication agent. It
registers with `polkitd` for one login session, runs the
`polkit-agent-helper-1` conversation, and exposes a small JSON protocol over a
Unix socket so a frontend can render the dialog and collect the password.

It is not `polkitd`. `polkitd` is the system authority daemon and already exists
on every polkit system. `polkit-agentd` takes the session agent slot currently
held by agents such as `polkit-gnome`, `hyprpolkitagent` or `pkttyagent`.

```
pkexec / systemctl / udisks
        │ CheckAuthorization
        ▼
     polkitd ──BeginAuthentication──▶ polkit-agentd ──▶ helper ──▶ PAM
        ▲                                   │
        │                                   │ UI protocol (Unix socket)
        └──AuthenticationAgentResponse2─────┘
                                            ▼
                                    polkit.nvim / quickshell / DMS
```

The UI protocol is documented in [`docs/protocol.md`](docs/protocol.md). The
design decisions and the split from `polkit.nvim` are in
[`notes/DESIGN.md`](notes/DESIGN.md).

## Status

v0.1.0 is the first end-to-end implementation. The daemon exports the agent
object, registers a `unix-session` subject, implements the helper line protocol,
and supports the 3-attempt retry and cancellation semantics of `polkit-gnome`.

## Requirements

- Linux with polkit and a system bus.
- A logind session (`$XDG_SESSION_ID`), or logind access for the fallback.
- `polkit-agent-helper-1` via `/run/polkit/agent-helper.socket` or a setuid
  helper binary.
- Rust 1.85 or newer to build.
- A UI frontend. [`polkit.nvim`](https://github.com/lenitain/polkit.nvim) is the
  reference frontend; the bundled `polkit-agentd-ui-cli` is a terminal
  reference for development.

## Build and install

```sh
cargo build --release
install -Dm755 target/release/polkit-agentd ~/.local/bin/polkit-agentd
install -Dm755 target/release/polkit-agentd-ui-cli ~/.local/bin/polkit-agentd-ui-cli
```

Or:

```sh
cargo install --path .
```

## Replacing the current agent

Only one authentication agent can own a session. Stop the existing agent and
remove its startup entry. For a niri session, the relevant line is usually:

```kdl
// ~/.config/niri/startup.kdl
spawn-at-startup "/usr/lib/polkit-gnome/polkit-gnome-authentication-agent-1"
```

Replace it with:

```kdl
spawn-at-startup "polkit-agentd"
```

A ready-to-copy snippet is in [`contrib/niri.kdl`](contrib/niri.kdl). The daemon
must run as the session user and inside the session scope; starting it from
`niri`'s `spawn-at-startup` is the supported default. A systemd user unit is
provided in [`systemd/polkit-agentd.service`](systemd/polkit-agentd.service),
but a user service may not be in the logind session scope. If the daemon cannot
find a session, pass `--session-id` or start it from the compositor.

`polkit-gnome` is not killed automatically. Losing the only agent would leave
graphical applications unable to ask for privileges, so the swap is explicit.

## Configure the UI

The default UI command is `polkit-nvim-ui` from `PATH`. A complete config is in [`config.example.toml`](config.example.toml), and the
short version is:

```toml
# ~/.config/polkit-agentd/config.toml
[agent]
retry_interval_secs = 30
max_attempts = 3
object_path = "/org/polkit/Agent"

[ui]
command = ["footclient", "--app-id=polkit-nvim", "polkit-nvim-ui"]
connect_timeout_secs = 10
close_grace_secs = 3

[helper]
# socket = "/run/polkit/agent-helper.socket"
# path = "/usr/lib/polkit-1/polkit-agent-helper-1"

[log]
level = "info"
```

The daemon starts `ui.command` for each request and passes the socket path in
`POLKIT_AGENTD_SOCKET`. No cookie or password is passed through argv or the
environment.

For `footclient`, `--app-id=polkit-nvim` makes the window match a niri rule such
as:

```kdl
window-rule {
    match app-id=r#"^polkit[\w-]*$"#
    open-floating true
    open-maximized-to-edges false
    default-column-width {}
}
```

## CLI

```
polkit-agentd [OPTIONS]

  --config <PATH>
  --ui-command <PROGRAM>     replace ui.command[0]
  --ui-arg <ARG>             append to the UI command (repeatable)
  --helper-socket <PATH>     helper socket override (tests)
  --session-id <ID>          session id override (tests)
  --no-register              export the agent object without registering
  --log-level <LEVEL>        error, warn, info, debug, trace
  --object-path <PATH>       agent object path override
```

The daemon refuses to run as root. It owns an exclusive lock in
`$XDG_RUNTIME_DIR/polkit-agentd/lock`; a second instance exits with an error.

## Retry and cancellation

- At most 3 attempts. Every attempt opens a new helper connection with the same
  polkit cookie.
- A wrong password counts toward the PAM failure tally; the UI shows
  `attempt N/3`.
- There is no password cache.
- User cancellation returns
  `org.freedesktop.PolicyKit1.Error.Cancelled`.
- Exhausted attempts return an empty D-Bus success; polkitd reports the request
  as not authorized, matching `polkit-gnome`.
- A UI disconnect is treated as cancellation.
- `polkitd` restart is detected by comparing its bus owner; the daemon
  re-registers on the next retry tick.

## Security

- The daemon runs as the session user and never as root.
- The UI socket lives in a `0700` directory, is mode `0600`, and checks
  `SO_PEERCRED` against the daemon uid.
- The polkit cookie stays in the daemon. The UI only sees request metadata and
  sends passwords.
- Passwords are base64 in the local JSON protocol, decoded into
  `Zeroizing<Vec<u8>>`, written to the helper, and dropped. Base64 is encoding,
  not protection.
- Passwords, cookies and `respond` values are never logged.
- The setuid helper path is only a fallback when the socket-activated helper is
  not available; the cookie is passed on stdin.

## Tests

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

`tests/e2e.sh` runs the daemon on a private D-Bus with a fake helper and a fake
UI. It covers success, two failures followed by success, three failures, and
cancellation:

```sh
tests/e2e.sh
```

The real PAM path still needs a manual check: stop the current agent, start
`polkit-agentd`, and run `pkexec true` from a terminal. That test requires the
user's password and is not automated.

## Limitations

- v1 implements per-request UI processes only. The protocol reserves
  `hello.mode` for persistent frontends.
- Changing identity after the first prompt is not implemented.
- Action descriptions are not fetched; the UI shows `message`, `action_id`,
  `details`, and the caller/subject process chain.
- A systemd user service may need an explicit session id. The compositor
  startup path is the supported default.
- The helper spawn fallback depends on a setuid helper installed by the distro.

## License

MIT
