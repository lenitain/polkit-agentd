# polkit-agentd user guide

`polkit-agentd` is the resident polkit authentication agent for a login
session. It receives authentication requests from polkitd and opens a frontend
that asks you for a password or another PAM response. The frontend is
replaceable; the daemon keeps the session's authentication state.

This guide describes what you will see and what the daemon does. For
installation and startup, see [INSTALL.md](INSTALL.md). For the frontend wire
protocol, see [PROTOCOL.md](PROTOCOL.md).

## Before you start

You need:

- a running `polkit-agentd` in your login session;
- a frontend that implements the daemon's UI protocol, such as
  [polkit.nvim](https://github.com/lenitain/polkit.nvim);
- polkit and its authentication helper installed by the distribution.

The daemon runs as your session user. Do not start it with `sudo`; it refuses
uid 0.

Only one authentication agent can own a session. If another agent such as
`polkit-gnome` or `hyprpolkitagent` is already running, `polkit-agentd` logs a
message and keeps retrying. Stop the old agent if you want this one to take
over.

## When a prompt appears

A prompt appears when an application asks polkit for permission and polkitd
sends the request to the registered agent. Typical triggers are `pkexec`,
`systemctl` and disk-management operations.

`polkit-agentd` starts the configured frontend for each request. The prompt
usually shows:

- the action and the localized message from polkitd;
- the process that is asking, including its command line and parent chain when
  available;
- the account or accounts that can authenticate;
- the current attempt and the maximum number of attempts;
- the PAM prompt, such as a password request.

The exact layout and keys depend on the frontend. The daemon only supplies the
request information and collects your response.

Requests are handled one at a time. If more than one request is waiting, some
frontends show how many are queued.

## Answering a prompt

If only one identity is offered, a frontend normally selects it for you. If
several are offered, choose one in the frontend before the password prompt
starts.

Type the requested response on the frontend's input line. Password prompts do
not display the characters you type. Some PAM prompts are visible, such as a
login name.

An empty response is allowed and is different from cancelling. Submit it when
the prompt accepts an empty value; PAM may still reject an empty password.

Submit or cancel using the frontend's own controls. In `polkit.nvim`, `:w`
submits and `:q` cancels; see [its user guide](https://github.com/lenitain/polkit.nvim/blob/main/docs/SPEC.md).

## If the password is wrong

The frontend shows the PAM error and asks again, with the attempt count
increased. The default maximum is three attempts.

Every attempt starts a new PAM conversation. The daemon does not cache
passwords.

After the last failed attempt, the request ends as not authorized. The
application receives an authorization failure and the prompt closes. Cancelling
does not count as a failed attempt.

## If you cancel

Cancel from the frontend, or close its window. The daemon stops the PAM
conversation and the application receives a cancellation result.

The daemon also cancels a request when polkitd cancels it, for example because
the calling application exited, or when the daemon is shutting down.

## Results you may see

| What happened | What you see | What the application gets |
| --- | --- | --- |
| Authentication succeeded | the prompt closes | the requested action continues |
| Wrong password, attempts remain | PAM error and a new prompt | the request stays open |
| Attempts exhausted | the prompt closes with a failure result | the action is not authorized |
| You cancel | the prompt closes | a cancellation result |
| The frontend or helper fails | the prompt reports an error if it is open, then closes | an error result |

If the prompt cannot start or the helper is unavailable, the request fails and
the application reports an error. The daemon logs the cause. Check the log with
`journalctl --user -u polkit-agentd` when it runs as a user service.

## Starting and stopping

Start the daemon from your session startup or a systemd user service. It must
run inside your login session so that polkitd accepts it. See
[INSTALL.md](INSTALL.md) for both setups.

One daemon runs per user runtime directory. A second instance exits with an
error. `polkitd` may restart independently; the daemon detects the new
polkitd instance and registers again.

On `SIGINT` or `SIGTERM`, the daemon cancels pending prompts, unregisters from
polkitd and exits. Stopping the daemon while an application is waiting ends
that prompt as cancelled.

`--no-register` is for testing the frontend without taking over the session. It
does not receive real polkit requests.

## Configuration

The daemon reads `$XDG_CONFIG_HOME/polkit-agentd/config.toml`, or
`~/.config/polkit-agentd/config.toml` when `XDG_CONFIG_HOME` is unset. A
missing file uses the defaults; a file that cannot be parsed prevents startup.

| Setting | Default | What it changes |
| --- | --- | --- |
| `agent.max_attempts` | `3` | how many times you can try before the request fails |
| `agent.retry_interval_secs` | `30` | how often to retry when another agent owns the session |
| `ui.command` | `nvim -c 'lua require("polkit").run()'` | the program that shows the prompt |
| `ui.connect_timeout_secs` | `10` | how long to wait for the prompt to connect |
| `ui.close_grace_secs` | `3` | how long to wait for the prompt to close |
| `log.level` | `info` | how much detail the daemon logs |

`ui.command` must be able to open a window. A terminal editor usually needs a
terminal emulator in the command. The daemon passes the socket path to the
frontend in `POLKIT_AGENTD_SOCKET`; the frontend process must inherit it.

Advanced settings such as `agent.object_path` and `helper.socket` or
`helper.path` are for tests and unusual installations. `config.example.toml`
lists them with their defaults.

## Command-line options

| Option | When to use it |
| --- | --- |
| `--config <PATH>` | use a different configuration file |
| `--ui-command <PROGRAM>` | try a different prompt program without editing the config |
| `--ui-arg <ARG>` | add an argument to `--ui-command`; repeatable |
| `--log-level <LEVEL>` | get more or less detail in the log |
| `--session-id <ID>` | when the daemon cannot find your logind session |
| `--no-register` | test a frontend without registering with polkitd |
| `--helper-socket <PATH>` | test with a specific helper socket |
| `--object-path <PATH>` | test or customize the agent object path |
| `--help`, `--version` | show command-line help or the version |

`--ui-arg` is only used together with `--ui-command`. `--no-register` prevents
the daemon from receiving real polkit requests; `--helper-socket` and
`--object-path` change endpoints for tests or custom setups.

## Security and privacy

- The daemon runs as your session user, never as root.
- The polkit cookie stays in the daemon. A frontend never sees it.
- Passwords travel from the frontend to the daemon over a user-only Unix
  socket, then to the PAM helper. Passwords are never written to the daemon
  log, and no password is cached.
- The frontend cannot call the PAM helper or register with polkitd.
- The helper performs the privileged credential check. The daemon does not
  gain privileges.

## Limits

- A frontend is required. The daemon alone cannot ask you for a password.
- One request is handled at a time; later requests wait.
- Identity is chosen once per request. Changing it after the first prompt is
  not supported.
- Action descriptions are not fetched. The prompt shows the localized message,
  action id and details supplied by polkitd.
- Each request gets a new frontend process. Persistent frontend connections are
  reserved for a later protocol version.
- The spawned helper fallback requires a setuid helper installed by the
  distribution. The socket-activated helper is preferred.

## For frontend developers

The UI protocol is documented in [PROTOCOL.md](PROTOCOL.md). The
architecture and design decisions are in [DESIGN.md](DESIGN.md).
