# polkit-agentd UI protocol, version 1

Wire reference for protocol version 1. User-facing behavior is in
[SPEC.md](SPEC.md); the design rationale is in [DESIGN.md](DESIGN.md).

The daemon owns the session's polkit agent: D-Bus registration, the cookie, PAM
conversations, retries and cancellation. A frontend renders requests and
collects responses; it never sees the cookie and never talks to
`polkit-agent-helper-1`.

The protocol runs over a Unix stream socket, with one UTF-8 JSON object per
line. Secrets are base64 strings because JSON strings cannot carry arbitrary
bytes. Lines longer than 1 MiB are rejected.

## Socket

The daemon listens on `$XDG_RUNTIME_DIR/polkit-agentd/ui.sock`, or a per-uid
directory under the temporary directory when `XDG_RUNTIME_DIR` is unset. The
directory is mode `0700` and the socket is mode `0600`. The daemon checks
`SO_PEERCRED` on every accepted connection and rejects a peer whose uid differs
from its own.

When the daemon starts the UI, it sets:

```
POLKIT_AGENTD_SOCKET=/run/user/1000/polkit-agentd/ui.sock
```

No secret is passed in the environment or on the command line.

## Version negotiation

The UI must send `hello` first:

```json
{"type":"hello","version":1,"pid":1234,"mode":"per_request"}
```

`version` must be `1`. `mode` is `"per_request"` in v1; a future persistent mode
will use another value. The daemon closes the connection and terminates the
frontend on any other version.

## Messages

Every message has a `type`. Messages tied to a request carry an `id` generated
by the daemon; UI messages must use the id they received.

### Daemon to UI

`auth_request` starts one authentication request. It follows `hello`.

```json
{
  "type": "auth_request",
  "id": "7-1",
  "action": {
    "id": "org.freedesktop.policykit.exec",
    "message": "Authentication is required to run a program as another user",
    "icon_name": ""
  },
  "details": {
    "polkit.caller-pid": "1234",
    "polkit.subject-pid": "1234"
  },
  "caller": {
    "pid": 1234,
    "cmdline": ["pkexec", "true"],
    "exe": "/usr/bin/pkexec",
    "cwd": "/home/lenitain",
    "comm": "pkexec",
    "parents": [
      {"pid": 1200, "comm": "bash", "cmdline": ["bash"], "exe": "/usr/bin/bash"}
    ]
  },
  "subject": null,
  "identities": [
    {"kind": "unix-user", "uid": 1000, "username": "lenitain"}
  ],
  "attempt": 1,
  "max_attempts": 3,
  "pending": 0
}
```

`message` is already localized by polkitd using the locale passed when the
agent was registered. `details` is the raw `a{ss}` from polkitd. `caller` and
`subject` are optional `/proc` enrichments; they are informational and may be
`null` when a process has exited or cannot be inspected. `pending` is the number
of requests waiting behind this one.

`prompt` asks for one PAM response:

```json
{"type":"prompt","id":"7-1","text":"Password:","echo":false,"attempt":1,"max_attempts":3}
```

`echo=false` means the UI must not display the typed characters. `echo=true` is
a non-secret prompt such as a login name.

`info` and `error` carry PAM text:

```json
{"type":"info","id":"7-1","text":"Press Enter to continue"}
{"type":"error","id":"7-1","text":"Authentication failure","attempt":1,"max_attempts":3}
```

`error` is also used between attempts. The request stays open; the next message
is usually a new prompt for the next attempt.

`cancel_request` is reserved for a persistent frontend. The v1 daemon does not
emit it; every terminal state is reported with `done`. A frontend should still
accept it and close the request if it arrives.

```json
{"type":"cancel_request","id":"7-1","reason":"cancelled"}
```

`done` is the final message. The daemon closes the connection afterwards.

```json
{"type":"done","id":"7-1","result":"success","message":null}
```

`message` is a human-readable detail for failures and cancellations, or `null`.

Results:

| result | meaning |
| --- | --- |
| `success` | PAM authentication succeeded; the D-Bus call returns success |
| `failure` | authentication failed or attempts were exhausted; the D-Bus call returns success without authorization |
| `cancelled` | the user, polkitd or the daemon cancelled the request; the D-Bus call returns `Cancelled` |
| `error` | infrastructure failure in the UI, helper or protocol; the D-Bus call returns an error |

### UI to daemon

`select_identity` chooses one of the identities from `auth_request`. The daemon
waits for it before starting the helper, even when only one identity is offered;
a frontend may send it immediately.

```json
{"type":"select_identity","id":"7-1","uid":1000}
```

`respond` answers the current `prompt`. `value` is base64 of the bytes to send
to PAM; the decoded bytes must not contain a newline or carriage return. An
empty value (`""`) is valid and is distinct from cancelling.

```json
{"type":"respond","id":"7-1","value":"aHVudGVyMg=="}
```

`cancel` cancels the request:

```json
{"type":"cancel","id":"7-1"}
```

A UI that exits or closes the socket between messages is treated as cancelling.
A partial or malformed message is a protocol error.

## State

```
UI                          daemon
 │ hello ─────────────────▶ │
 │ ◀─────────────── auth_request
 │ select_identity ───────▶ │
 │ ◀──────── prompt / info / error
 │ respond ───────────────▶ │
 │ ◀──────── next prompt/info/error, or done
 │ cancel ────────────────▶ │ done(cancelled)
```

polkitd can cancel through `CancelAuthentication`, which also ends in
`done(cancelled)`.

A request ID stays the same across retries. `attempt` starts at 1 and increases
only after a failed attempt. A request selects one identity; the daemon starts
the helper after `select_identity`, and sending another `select_identity` for
the same request is an unexpected message. Changing identity after the first
prompt is not supported in v1.

## Security

- The cookie is generated by polkitd and never leaves the daemon.
- Passwords travel UI → daemon → helper over Unix sockets. Base64 is encoding,
  not protection.
- The daemon zeroizes the decoded response, the base64 response string and the
  protocol line buffer, and never logs passwords, cookies or `respond` values.
- The UI socket is user-only and peer-uid checked. The daemon runs as the
  session user; the helper performs the privileged verification.
