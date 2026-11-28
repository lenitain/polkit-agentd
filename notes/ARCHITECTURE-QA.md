# Editor contracts and frontend boundaries

This note records two architecture questions that came up after the initial
implementation:

1. Why `git commit` can use nvim as its editor without a `git.nvim` plugin.
2. Whether `polkit.nvim` is still needed once the `polkit-agentd` backend
   exists.

The short answers are: Git uses a file-and-process-lifetime contract, and
`polkit.nvim` is one optional UI frontend for a backend that cannot authenticate
without some UI.

## Git: a file and a process lifetime

`git commit` does not talk to nvim over RPC and does not need a plugin. It
executes an editor command and waits for that process to exit.

```
git commit
  │
  ├─ resolve editor: GIT_EDITOR > core.editor > VISUAL > EDITOR > vi
  ├─ write .git/COMMIT_EDITMSG (template, status comments; diff with -v)
  ├─ fork/exec nvim .git/COMMIT_EDITMSG
  ├─ wait for nvim to exit
  └─ read the file, strip comments, commit
```

nvim only edits the file it was given: `:wq` writes it and exits. Git reads the
file afterwards. It does not inspect nvim's buffers and does not know whether
another nvim instance is running.

On this machine:

```sh
$ git var GIT_EDITOR
nvim
$ printf '%s %s\n' "$EDITOR" "$VISUAL"
nvim nvim
$ git config --get core.editor
(no core.editor)
```

The diff that sometimes appears in the commit message is written by Git, not by
nvim. It is present with `git commit -v` or `commit.verbose=true`; Git places it
in the message file as commented text.

### What nvim ships built in

Neovim has runtime support for Git's text files, not a Git client:

- `COMMIT_EDITMSG`, `MERGE_MSG` and `TAG_EDITMSG` map to the `gitcommit`
  filetype (`/usr/share/nvim/runtime/lua/vim/filetype.lua`).
- `ftplugin/gitcommit.vim` sets `textwidth=72`, `formatoptions`, comment
  characters and provides a small `:DiffGitCached` command.
- `syntax/gitcommit.vim` highlights the summary, trailers, comments and the
  diff region, including `syntax/diff.vim`.

These are editing aids. They do not stage, commit, push, show status or manage
branches. Plugins such as `git.nvim` or fugitive implement those Git operations;
they are not required for Git to call nvim as an editor.

### When RPC is relevant

By default Git starts a new nvim process in the foreground. If nvim is already
running elsewhere, Git does not find it.

To reuse a running nvim, the editor command can be a wrapper that speaks
msgpack-RPC and blocks until the file is written and closed:

```sh
git config --global core.editor "nvr --remote-wait"
```

`nvr` (neovim-remote) implements that wait. Neovim itself exposes `--server` and
`--remote-expr`, but there is no built-in `--remote-wait` equivalent. RPC is an
optional integration for reusing a running editor, not part of Git's default
editor contract.

GUI editors need a `--wait` flag for the same reason: their launching command
returns before the user edits, and Git would read an empty file. A terminal nvim
blocks by default, so it works without extra arguments.

## Polkit: a resident agent and a multi-turn conversation

Polkit has a different contract:

```
polkitd ──BeginAuthentication──▶ authentication agent
                                      │
                                      ├─ D-Bus registration and cookie
                                      ├─ polkit-agent-helper-1 / PAM
                                      └─ a UI client for prompts
```

`polkitd` does not have a file to hand to an editor and does not launch a UI. It
pushes a method call to a D-Bus object that an agent has already registered for
the session. The agent must be resident before the request arrives. PAM may then
ask for a password, an OTP or another response, report errors and allow retries;
the cookie and helper state stay in the agent.

A one-shot editor process is therefore not a sufficient UI contract. The agent
needs a frontend that can render request metadata, collect responses, show PAM
messages and handle cancellation across a conversation. `polkit-agentd` owns
that state machine and exposes a JSON UI protocol over a Unix socket.

### Is polkit.nvim still needed?

`polkit-agentd` is the backend. `polkit.nvim` is one UI frontend. The backend
alone has no way to ask the user for a password.

| Setup | Complete? |
| --- | --- |
| `polkit-agentd` only | no; requests have no UI and fail |
| `polkit-agentd` + `polkit-agentd-ui-cli` | yes; terminal UI |
| `polkit-agentd` + `polkit.nvim` | yes; nvim UI |
| `polkit-agentd` + quickshell/DMS frontend | yes; another UI |
| `polkit-agentd` with a built-in TUI | yes; UI embedded in the daemon |

So `polkit.nvim` is not required by the protocol, but some UI client is required.
If the nvim frontend is wanted, its code still exists even if it is merged into
the daemon repository or passed as an inline `-c` Lua script. Merging
repositories removes a repository boundary, not the UI implementation.

The two-project split is the greetd model: a stable backend protocol with
multiple frontends. `polkit.nvim` is one frontend, `polkit-agentd-ui-cli` is a
reference frontend, and quickshell/DMS can implement the same protocol. The
backend can be used without any nvim-specific code.

The name used in this discussion was sometimes `polkit-authd`. The implemented
binary is `polkit-agentd`; it is the same per-session authentication agent role,
not the system `polkitd` authority.

## Summary

- Git: one-shot editor, one file, process exit. No plugin and no RPC required.
- Nvim's built-in Git support is `gitcommit` filetype/syntax/ftplugin, not a Git
  client.
- RPC with `nvr --remote-wait` is optional and only reuses a running nvim.
- Polkit: resident D-Bus agent, cookie, PAM conversation. A UI client is
  required.
- `polkit-agentd` is the backend; `polkit.nvim` is an optional nvim frontend.
- Keeping two projects gives the greetd-like frontend ecosystem; merging them
  does not remove the need for UI code.
