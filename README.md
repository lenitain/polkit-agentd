# polkit-agentd

A resident polkit authentication agent with a replaceable frontend.

Polkit authentication has three parts: polkitd owns policy and temporary
authorizations, a session agent owns the D-Bus slot and the PAM conversation,
and a dialog asks the user for a password. Most agents ship all three in one
program. `polkit-agentd` keeps the resident backend and exposes the dialog as a
small JSON protocol over a Unix socket.

The daemon runs for the whole login session. It registers with polkitd,
receives authentication requests, keeps the polkit cookie, talks to
`polkit-agent-helper-1`, enforces retries and cancellation, and starts a
frontend for each request. The frontend only renders the request and collects
the response.

```
polkitd ──BeginAuthentication──▶ polkit-agentd ──▶ polkit-agent-helper-1 ──▶ PAM
                                      │
                                      │ JSON over a Unix socket
                                      ▼
                              polkit.nvim or another frontend
```

## Why this split

A polkit agent must already be running when a request arrives. Putting the
whole agent inside an editor means the session has no agent until that editor
starts, and it makes the editor responsible for D-Bus registration, the cookie,
the PAM conversation and cancellation.

Keeping those responsibilities in one small daemon gives the session a stable
agent and leaves the dialog replaceable. A frontend can be a Neovim plugin, a
desktop shell widget, a quickshell panel or a small terminal program. The
daemon does not contain frontend-specific code.

## What the daemon guarantees

- One resident agent per login session, running as that session's user.
- One authentication request at a time; later requests wait in a queue.
- Three attempts by default, a new helper connection for every attempt, and no
  password cache.
- A clear difference between an empty password, a wrong password, a failed PAM
  conversation and a cancelled dialog.
- The polkit cookie stays in the daemon; a frontend never sees it.
- The daemon refuses to run as root.

## Status

Version 0.1.0 implements the complete per-request flow: D-Bus registration,
`unix-session` subjects, the helper line protocol, retries, cancellation and
per-request frontend processes. Persistent frontend connections and changing
identity after the first prompt are reserved for later protocol versions.

The reference frontend is [polkit.nvim](https://github.com/lenitain/polkit.nvim).
For a graphical session, use a GUI frontend that implements the UI protocol.
Any frontend that implements the UI protocol can be used instead.

Linux only. A frontend is required; the daemon alone has no way to ask for a
password. The project is MIT licensed.

## Documentation

- [SPEC.md](docs/SPEC.md) is the user guide for prompts, results and settings.
- [INSTALL.md](docs/INSTALL.md) covers installation, startup, configuration,
  upgrading and removal.
- [DESIGN.md](docs/DESIGN.md) explains the architecture, the tradeoffs and the
  intended direction.
- [CHANGELOG.md](docs/CHANGELOG.md) records notable changes.
