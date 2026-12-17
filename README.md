# atto-agent.rs

Concurrent agent runtime for [Atto Studio](https://github.com/atto-studio).

**Rust prototype.** Session tracks attached views independently of irreversible cancellation. It runs no background tasks. The broader capabilities and acceptance criteria below remain design goals.

## Local checks

With stable Rust and Cargo installed, run `cargo test --offline --all-targets` from the repository root. The initial tests use only the standard library.

## Scope and ownership

Owns lifecycle and supervision, not provider inference.

## Planned capabilities

- Stable identities, bounded mailboxes, delegation and supervision.
- Cancellation, restart policy and durable lifecycle.

## Security and correctness requirements

Child capabilities cannot exceed parent grants; fence stale workers; bound restart storms. Fail closed on invalid input or missing authorization. Record actionable errors without secrets.

## Initial acceptance criteria

Test isolated agents, cancellation, duplicate completion and restart after injected failure. Record exact source revisions, commands, platform and actual outcomes; distinguish VERIFIED, FAILED and NOT_EXECUTED.

## Dependencies and integration

- [Desktop IDE](https://github.com/atto-studio/atto-studio.rs)
- [Harness](https://github.com/atto-studio/atto-harness.rs)
- [Agent runtime](https://github.com/atto-studio/atto-agent.rs)
- [Internal protocol](https://github.com/atto-studio/atto-studio-protocol.rs)
- [Atto language and tooling](https://github.com/atto-lang): canonical syntax and upstream compiler services.

Links identify integration boundaries, not released dependencies. Pin compatible revisions once interfaces exist.

## Roadmap

1. Define architecture, interfaces and threat model.
2. Create minimal buildable scaffolding and deterministic fixtures.
3. Implement acceptance criteria and negative tests.
4. Qualify applicable macOS, Linux and Windows targets, including ARM64 and x86-64, before claiming support.

## Contributing and licensing

Use focused pull requests with reproducible evidence. Do not commit secrets or private source. Report suspected vulnerabilities privately to maintainers rather than publishing exploit details. License selection and a dedicated disclosure channel remain pending; public visibility is not a license grant.
