# Installing polkit-agentd

This document covers obtaining, installing, starting, configuring, upgrading
and removing `polkit-agentd`. It also describes the files a distribution
package should install. Paths in commands are relative to the repository root
unless stated otherwise.

## Requirements

- Linux with polkit and a system D-Bus.
- systemd-logind and a login session. The daemon registers a `unix-session`
  subject, so it must run inside the session, as the session user.
- `polkit-agent-helper-1`, normally installed by the distribution's polkit
  package. The daemon prefers `/run/polkit/agent-helper.socket` and falls back
  to the setuid helper binary.
- A frontend that implements the UI protocol. A GUI frontend is the normal
  choice for a graphical session. The reference frontend is
  [polkit.nvim](https://github.com/lenitain/polkit.nvim).
- Rust 1.85 or newer when building from source.

The daemon must not run as root. The PAM helper performs the privileged
verification; the daemon only coordinates the conversation.

## Obtain

This repository does not publish prebuilt binaries, release archives or
distribution packages. Build from a checkout, or install with Cargo:

```sh
git clone https://github.com/lenitain/polkit-agentd.git
cd polkit-agentd
cargo install --path . --root ~/.local --locked
```

`--root ~/.local` puts the binary at `~/.local/bin/polkit-agentd`, which is the
path used by the included systemd unit. Make sure `~/.local/bin` is on `PATH`
if you want to run `polkit-agentd` by name.

Alternatively, build and install manually:

```sh
cargo build --release --locked
install -Dm755 target/release/polkit-agentd ~/.local/bin/polkit-agentd
```

To install from the Git repository without a checkout:

```sh
cargo install --git https://github.com/lenitain/polkit-agentd \
  --root ~/.local --locked
```

Verify the binary:

```sh
~/.local/bin/polkit-agentd --version
```

If a distribution package exists, prefer it. The packaging section below lists
the expected files and the unit change a package needs.

## Configure

The daemon reads `$XDG_CONFIG_HOME/polkit-agentd/config.toml`, or
`~/.config/polkit-agentd/config.toml` when `XDG_CONFIG_HOME` is unset. A missing
file means built-in defaults.

Start from the example:

```sh
mkdir -p ~/.config/polkit-agentd
cp config.example.toml ~/.config/polkit-agentd/config.toml
```

The important section is `ui.command`. It is the program and arguments the
daemon starts for each request. For a graphical session, set it to a GUI
frontend that implements the protocol and can open a window. The daemon passes
the socket path in `POLKIT_AGENTD_SOCKET`; the frontend process must inherit it.

The daemon starts frontends without a terminal, so a terminal frontend such as
`polkit.nvim` needs a terminal emulator in the command. Check how the terminal
passes a command; some use `-e` before the program, others take the program
directly. A terminal server or multiplexer may need an explicit option to pass
the client environment. One started before the daemon will not have
`POLKIT_AGENTD_SOCKET`; pass the environment or restart it from the current
session.

If the daemon's environment does not have `nvim` on `PATH`, use the absolute
path. The same applies to the terminal emulator.

The main settings and their defaults are in [SPEC.md](SPEC.md);
`config.example.toml` lists every key. The helper overrides are mainly for
tests and unusual installations; normal systems use the socket-activated
helper or the distribution's setuid helper.

### Memory locking

The daemon zeroizes the base64 response and the protocol line buffer. To keep
passwords out of swap as well, enable memory locking:

```toml
[security]
lock_memory = true
```

The daemon then calls `mlockall(MCL_CURRENT | MCL_FUTURE)` and refuses to start
if the kernel rejects it. A session user cannot raise the hard
`RLIMIT_MEMLOCK` from a user unit. Raise it before the session starts, for
example with a system-level drop-in:

```ini
# /etc/systemd/system/user@.service.d/limit-memlock.conf
[Service]
LimitMEMLOCK=infinity
```

Run `systemctl daemon-reload` and log out and back in afterwards. Leave the
option off when the limit cannot be raised; zeroization still applies, but the
kernel may swap password pages.

## Start

### systemd user service

The repository includes `systemd/polkit-agentd.service`:

```sh
mkdir -p ~/.config/systemd/user
cp systemd/polkit-agentd.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now polkit-agentd.service
```

Check it:

```sh
systemctl --user status polkit-agentd.service
journalctl --user -u polkit-agentd.service -f
```

The unit starts `%h/.local/bin/polkit-agentd`, which matches
`cargo install --root ~/.local`. If you installed the binary elsewhere, edit
`ExecStart` or use a drop-in.

The unit is ordered after `graphical-session.target`. Some compositors do not
activate that target. If the service starts before the session is ready, or
cannot resolve a session id, use the session startup path instead, or pass
`--session-id` in `ExecStart`.

A systemd user service may run outside the logind session scope. The daemon
then falls back to logind `GetSessionByPID`; if that also fails, start it from
the session's startup mechanism. When in doubt, check:

```sh
loginctl session-status
printf '%s\n' "${XDG_SESSION_ID:-}"
```

### Session startup

Starting from the compositor's session startup is the supported default for
compositors that do not provide a convenient user service. For Hyprland:

```conf
exec-once = ~/.local/bin/polkit-agentd
```

Use the equivalent line in the startup file of another compositor or desktop.
The process must inherit the session environment and run as the session user.

### First run by hand

To test without installing a service:

```sh
~/.local/bin/polkit-agentd --log-level debug
```

The log should report the exported object, the session id and, unless
`--no-register` was used, registration as the session authentication agent.

## Replace the current agent

Only one authentication agent can own a session. Before starting
`polkit-agentd`, stop the current agent and remove its startup entry. Examples:

```sh
# A systemd user service, if that is how the old agent starts:
systemctl --user disable --now hyprpolkitagent.service

# A plain process:
pkill polkit-gnome
```

The exact service name depends on the distribution and the agent. Check for
`polkit-gnome`, `hyprpolkitagent`, `pkttyagent` or another agent in the
session's autostart configuration.

The daemon does not stop the old agent automatically. Removing the only agent
while `polkit-agentd` is not working leaves graphical applications unable to
ask for privileges, so the swap is explicit.

If both agents are running, the daemon logs that another authentication agent
already owns the session and retries every `agent.retry_interval_secs`. Stop
the old agent and wait for the retry, or restart the daemon.

## Verify

1. Confirm the service or process is running and the log says it registered.
2. Run a request from the graphical session:

   ```sh
   pkexec true
   ```

3. The configured frontend should open. A successful authentication returns
   silently; a cancelled dialog returns a cancellation error.
4. If a text prompt appears in the terminal instead, polkitd did not reach this
   agent. Check registration, the session id and whether another agent owns the
   session.

The helper and PAM path can also be tested with the repository's private-bus
end-to-end test; see Development below.

## Upgrade

For a source install:

```sh
cd polkit-agentd
git pull
cargo install --path . --root ~/.local --locked
systemctl --user restart polkit-agentd.service
```

For a manual install, rebuild and replace the binary, then restart the service
or the session startup process. A running daemon keeps the old binary until it
is restarted.

There is no database or on-disk state to migrate. The UI socket and lock file
are recreated at startup. Existing configuration keys keep their meaning within
protocol version 1.

## Uninstall

Stop the daemon before removing files:

```sh
systemctl --user disable --now polkit-agentd.service
```

If it was started from the session startup, remove that startup line and stop
the process.

Restore the previous agent before leaving the session without an agent. Then
remove the package files:

```sh
rm -f ~/.config/systemd/user/polkit-agentd.service
systemctl --user daemon-reload

rm -f ~/.local/bin/polkit-agentd
rm -rf ~/.config/polkit-agentd
rm -rf "${XDG_RUNTIME_DIR:?}/polkit-agentd"
```

The runtime directory contains the UI socket and lock file; it is safe to
remove after the daemon has stopped. If you used a different `--root` or config
path, remove those paths instead.

## Distribution packaging

A package should install:

| File                      | Suggested location                                 |
| ------------------------- | -------------------------------------------------- |
| `polkit-agentd`           | `/usr/bin/polkit-agentd`                           |
| `polkit-agentd.service`   | `/usr/lib/systemd/user/polkit-agentd.service`      |
| `config.example.toml`     | `/usr/share/doc/polkit-agentd/config.example.toml` |
| license and documentation | `/usr/share/doc/polkit-agentd/`                    |

The in-repository unit uses `%h/.local/bin/polkit-agentd` for a per-user source
install. A distribution package must change `ExecStart` to
`/usr/bin/polkit-agentd`, or ship a drop-in that does so.

Runtime dependencies are polkit (including `polkit-agent-helper-1`), D-Bus and
systemd-logind. The daemon itself runs unprivileged. The helper may be setuid
or socket-activated; the socket path is preferred when present.

The package should not enable the user service automatically for every user.
Enabling it is a per-user session decision, and only one agent can own a
session.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
tests/e2e.sh
```

`tests/e2e.sh` builds the debug binary and runs it on a private D-Bus session
with a fake helper and a fake frontend. It covers a successful login, two
failures followed by success, three failures, and cancellation. It does not
exercise a real PAM conversation.

The real PAM path needs a manual check: stop the current agent, start
`polkit-agentd`, and run `pkexec true` from the graphical session. That requires
the user's password.

## Troubleshooting

| Symptom                                                  | Action                                                                                                   |
| -------------------------------------------------------- | -------------------------------------------------------------------------------------------------------- |
| `another polkit-agentd is already running`               | Stop the other instance for this user. One daemon owns the runtime socket and lock.                      |
| `another authentication agent already owns this session` | Stop the old agent and remove its startup entry. The daemon retries.                                     |
| `cannot determine the logind session`                    | Start from the session startup, or pass `--session-id`. Check `loginctl session-status`.                 |
| `polkit-agentd must run as the session user, not root`   | Run it without `sudo`.                                                                                   |
| Frontend does not appear                                 | Check `ui.command`, the terminal wrapper, the absolute path to `nvim`, and the daemon log.               |
| Frontend starts but cannot connect                       | `POLKIT_AGENTD_SOCKET` was not inherited, or the terminal server reused an old environment.              |
| `no helper socket and no polkit-agent-helper-1 found`    | Install the distribution's polkit package, or set `helper.path`.                                         |
| `cannot lock process memory`                             | Raise the hard `RLIMIT_MEMLOCK` before the session, or set `security.lock_memory = false`.                |
| `unknown log level`                                      | Use `error`, `warn`, `info`, `debug` or `trace` in `log.level` or `--log-level`.                         |
| `cannot read ...: No such file or directory`             | An explicit `--config` path must exist. Remove the option to use the default path and its defaults.      |
| `pkexec` shows a text prompt                             | polkitd did not reach this agent. Check registration, the session and the current agent.                 |
| Service starts but has no session                        | Use session startup, or provide `--session-id`. A user service can sit outside the logind session scope. |
