# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0] - 2026-12-10

### Added

- A resident polkit authentication agent that handles one request at a time
  and queues later requests.
- System bus registration for `unix-session` subjects, re-registration after a
  polkitd restart, and one daemon per user runtime directory.
- The `polkit-agent-helper-1` conversation for each identity: a new helper
  connection per attempt, three attempts by default, and cancellation from the
  user or polkitd.
- UI protocol version 1: JSON over a user-only Unix socket, one frontend
  process per request, and prompts, errors and final results for the frontend.
- TOML configuration and command-line overrides for the UI command, timeouts,
  attempts, logging and test endpoints, plus a systemd user service.

### Security

- The polkit cookie stays in the daemon; passwords are not logged or cached,
  and the daemon refuses to run as root.

[Unreleased]: https://github.com/lenitain/polkit-agentd/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/lenitain/polkit-agentd/releases/tag/v0.1.0
