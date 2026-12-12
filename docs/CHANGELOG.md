# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.1] - 2026-12-12

### Added

- `security.lock_memory`, an opt-in `mlockall` mode for systems with a raised
  hard `RLIMIT_MEMLOCK`.

### Changed

- An explicit `--config` path that does not exist is now an error. A missing
  default configuration file still uses the built-in defaults.
- `--log-level` accepts only `error`, `warn`, `info`, `debug` and `trace`. An
  invalid `log.level` in the configuration file also prevents startup.
- `--ui-arg` now requires `--ui-command`.
- Command-line help groups testing and troubleshooting options separately.

### Security

- The base64 response string and the UI protocol line buffer are zeroized after
  use.

## [0.1.0] - 2026-12-10

### Added

- A resident polkit authentication agent that handles one request at a time
  and queues later requests.
- System bus registration for `unix-session` subjects, re-registration after a
  polkitd restart, and one daemon per user runtime directory.
- A `polkit-agent-helper-1` conversation for each identity: a new helper
  connection per attempt, three attempts by default, and cancellation from the
  user or polkitd.
- UI protocol version 1: JSON over a user-only Unix socket, one frontend
  process per request, and prompts, errors and final results for the frontend.
- TOML configuration and command-line overrides for the UI command, timeouts,
  attempts, logging and test endpoints, plus a systemd user service.

### Security

- The polkit cookie stays in the daemon; passwords are not logged or cached,
  and the daemon refuses to run as root.

[Unreleased]: https://github.com/lenitain/polkit-agentd/compare/v0.1.1...HEAD
[0.1.1]: https://github.com/lenitain/polkit-agentd/releases/tag/v0.1.1
[0.1.0]: https://github.com/lenitain/polkit-agentd/releases/tag/v0.1.0
