# polkit-agentd user guide

`polkit-agentd` is the resident polkit authentication agent for a login
session. It receives requests from polkitd, keeps the session's authentication
state, and starts a replaceable frontend that asks for a password or another
PAM response.

This guide covers prompts, results and settings; see [INSTALL.md](INSTALL.md)
for installation and startup, [PROTOCOL.md](PROTOCOL.md) for the frontend
protocol, and [DESIGN.md](DESIGN.md) for the architecture.

## Before you start

You need a running `polkit-agentd` in your login session, a frontend that
implements the UI protocol (normally a GUI, or
[polkit.nvim](https://github.com/lenitain/polkit.nvim)), and polkit with its
authentication helper installed by the distribution.

Run the daemon as your session user; it refuses uid 0, so `sudo` will not work.

Only one authentication agent can own a session. If another agent such as
`polkit-gnome` or `hyprpolkitagent` is running, `polkit-agentd` logs a message
and keeps retrying. Stop the old agent to let this one take over.

## When a prompt appears

When an application requests permission, polkit asks the registered agent;
typical triggers are `pkexec`, `systemctl` and disk-management operations.
`polkit-agentd` starts the configured frontend for each request.

The prompt usually shows the action and polkitd's localized message, the asking
process with its command line and parent chain when available, the accounts that
can authenticate, the current attempt and limit, and the PAM prompt. Layout and
keys belong to the frontend; the daemon supplies the request and collects your
response.

Requests run one at a time. A frontend may show how many requests are queued.

## Answering a prompt

If one identity is offered, the frontend normally selects it; with several,
choose one before the password prompt starts.

Type the response on the frontend's input line. Password prompts hide the
characters; other PAM prompts, such as a login name, may show them.

An empty response is allowed and is not a cancellation, though PAM may still
reject an empty password.

Submit or cancel with the frontend's own controls. In `polkit.nvim`, `:w`
submits and `:q` cancels; see
[its user guide](https://github.com/lenitain/polkit.nvim/blob/main/docs/SPEC.md).

## Results

| Outcome | What you see | What the application gets |
| --- | --- | --- |
| Authentication succeeds | the prompt closes | the requested action continues |
| Wrong password, attempts remain | a PAM error and a new prompt; the attempt count increases | the request stays open |
| Attempts exhausted | the prompt closes with a failure | the action is not authorized |
| You cancel or close the frontend | the prompt closes | a cancellation result |
| The frontend or helper fails | the prompt shows an error if it is still open, then closes | an error result |

The default limit is three attempts, each starting a new PAM conversation;
passwords are never cached, and cancelling does not count as a failed attempt.

The daemon also cancels when polkitd cancels the request (for example, the
calling application exited) or when the daemon shuts down. Cancelling stops the
PAM conversation.

If the prompt cannot start or the helper is unavailable, the request fails with
an error; the message includes the cause.

## Running

Start it from your session startup or a systemd user service; it must run inside
your login session, and [INSTALL.md](INSTALL.md) covers both setups. One daemon
runs per user runtime directory; a second instance exits with an error, and the
daemon registers again when polkitd restarts.

`SIGINT` or `SIGTERM` cancels pending prompts, unregisters from polkitd and
exits. Stopping the daemon while an application waits ends that prompt as
cancelled.

`--no-register` tests a frontend without taking over the session; it receives no
real polkit requests.

## Configuration

The daemon reads `$XDG_CONFIG_HOME/polkit-agentd/config.toml`, or
`~/.config/polkit-agentd/config.toml` when `XDG_CONFIG_HOME` is unset. A missing
default file uses built-in defaults. An explicit `--config` path must exist; an
unreadable or invalid file, including an invalid `log.level`, prevents startup.

| Setting | Default | Effect |
| --- | --- | --- |
| `agent.max_attempts` | `3` | how many attempts before the request fails |
| `agent.retry_interval_secs` | `30` | how often to retry when another agent owns the session |
| `ui.command` | `nvim -c 'lua require("polkit").run()'` | the program that shows the prompt |
| `ui.connect_timeout_secs` | `10` | how long to wait for the frontend to connect |
| `ui.close_grace_secs` | `3` | how long to wait for the frontend to exit |
| `log.level` | `info` | log detail |
| `security.lock_memory` | `false` | lock process memory with `mlockall` so passwords are not swapped |

`ui.command` is the program and arguments started for each request. It must
implement the UI protocol and open a window; a terminal frontend such as
`polkit.nvim` also needs a terminal emulator in the command. The daemon passes
the socket path in `POLKIT_AGENTD_SOCKET`; the frontend process must inherit it.

Advanced settings such as `agent.object_path` and `helper.socket` or
`helper.path` are for tests and unusual installations. `config.example.toml`
lists them with their defaults.

## Command-line options

| Option | Effect |
| --- | --- |
| `--config <PATH>` | use another configuration file; the file must exist |
| `--ui-command <PROGRAM>` | replace the configured prompt program |
| `--ui-arg <ARG>` | add an argument to `--ui-command`; repeatable and requires `--ui-command` |
| `--log-level <LEVEL>` | set `error`, `warn`, `info`, `debug` or `trace` |
| `--session-id <ID>` | set the logind session id when it cannot be found |
| `--no-register` | test a frontend without registering with polkitd |
| `--helper-socket <PATH>` | test with a specific helper socket |
| `--object-path <PATH>` | test or customize the agent object path |
| `--help`, `--version` | show command-line help or the version |

## Security and privacy

- The daemon runs as your session user, never root.
- The polkit cookie stays in the daemon; a frontend never sees it.
- Passwords go from the frontend to the daemon over a user-only Unix socket,
  then to the PAM helper; they are never logged or cached.
- The base64 response and protocol line buffer are zeroized after use, and
  `security.lock_memory` locks process memory when the system limit allows.
- The frontend cannot call the PAM helper or register with polkitd; the helper
  performs the privileged check, so the daemon gains no privileges.

## Limits

- A frontend is required, and one request runs at a time; later requests wait.
- The identity is chosen once per request and cannot change after the first
  prompt.
- Action descriptions are not fetched; the prompt shows the localized message,
  action id and details from polkitd.
- Each request gets a new frontend process; persistent connections are reserved
  for a later protocol version.
- The spawned helper fallback needs a setuid helper from the distribution; the
  socket-activated helper is preferred.
- Memory locking is opt-in and needs a raised hard `RLIMIT_MEMLOCK` before the
  session starts; without it, password pages can be swapped.
