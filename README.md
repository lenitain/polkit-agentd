# polkit-agentd

A resident polkit authentication agent with a replaceable frontend.

Polkit authentication has three parts: polkitd owns policy and temporary
authorizations, a session agent owns the D-Bus slot and the PAM conversation,
and a dialog asks the user for a password. Most agents ship all three in one
program. `polkit-agentd` keeps the resident backend and exposes the dialog as a
small JSON protocol over a Unix socket.

```
polkitd ──BeginAuthentication──▶ polkit-agentd ──▶ polkit-agent-helper-1 ──▶ PAM
                                      │
                                      │ JSON over a Unix socket
                                      ▼
                              polkit.nvim or another frontend
```

The daemon runs for the whole login session. It registers with polkitd, receives
authentication requests, keeps the polkit cookie, talks to
`polkit-agent-helper-1`, enforces retries and cancellation, and starts a
frontend for each request. The frontend only renders the request and collects
the response.

## Why this split

A polkit agent must already be running when a request arrives. Putting the whole
agent inside an editor means the session has no agent until that editor starts,
and it makes the editor responsible for D-Bus registration, the cookie, PAM and
cancellation. Keeping those responsibilities in one small daemon gives the
session a stable agent and leaves the dialog replaceable. A frontend can be a
Neovim plugin, a desktop shell widget, a quickshell panel or a small terminal
program; the daemon contains no frontend-specific code.

## What it guarantees

- One agent per login session, running as the session user.
- One authentication request at a time; later requests wait.
- Three attempts by default, a new helper connection for every attempt, and no
  password cache.
- Empty responses, wrong passwords, failed PAM conversations and cancelled
  dialogs stay distinct.
- The polkit cookie never leaves the daemon, and a frontend never sees it.
- The daemon refuses to run as root.

## Status

Version 0.1.0 implements the complete per-request flow: D-Bus registration,
`unix-session` subjects, the helper line protocol, retries, cancellation and
per-request frontend processes. Persistent frontend connections and identity
changes after the first prompt are reserved for later protocol versions.

The reference frontend is [polkit.nvim](https://github.com/lenitain/polkit.nvim).
Any frontend that implements the UI protocol works, including a GUI frontend
for a graphical session.

Linux only. A frontend is required; the daemon alone cannot ask for a password.
The project is MIT licensed.

## Documentation

- [SPEC.md](docs/SPEC.md): prompts, results and settings.
- [INSTALL.md](docs/INSTALL.md): installation, startup, configuration, upgrades
  and removal.
- [DESIGN.md](docs/DESIGN.md): architecture, tradeoffs and direction.
- [PROTOCOL.md](docs/PROTOCOL.md): the frontend wire protocol.
- [CHANGELOG.md](docs/CHANGELOG.md): notable changes.
