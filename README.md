# atto-agent.rs

Concurrent agent runtime for [Atto Studio](https://github.com/atto-studio).

> Status: local hardened scaffold of the concurrent agent runtime, with supervision, epoch fencing and crash recovery tests. Nothing is published; Linux CI passed on GitHub Actions; Windows and other non-host platforms are NOT_EXECUTED.

## Implementation status

- Agent lifecycle and supervision with bounded mailboxes (`MAX_MAILBOX_CAPACITY`), restart-storm limits and quarantine.
- Compatibility `Session` contract from the earlier prototype: tracks attached views independently of irreversible cancellation and runs no background tasks.
- Delegation enforces capability subset narrowing; unapproved capabilities are rejected.
- Monotonic epochs fence stale workers after restart or recovery.
- Append-only JSONL lifecycle journal with recovery that tolerates a truncated trailing record and rejects stale epochs.

## Build and test

Use a current stable Rust toolchain (verified with rustc/cargo 1.98.0):

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-targets --all-features
```

## Verification record

- Date: 2026-12-20
- Platform: macOS 26.6.2 arm64 (Apple Silicon)
- Toolchain: rustc 1.98.0 (88d9e12ae 2026-08-18), cargo 1.98.0 (797e8a9bc 2026-08-05)
- Implementation revision: `443af303c5f66c6219bd172e100a209877cc0218` (this README status update is the following documentation-only commit)
- Source audit: no `LICENSE` file added (licensing pending); `#![forbid(unsafe_code)]`; crate lints deny `clippy::all` and `missing_docs`; shell-interpolation greps clean; `src` has no `unwrap`/`expect` (test code uses `expect` only in tests).
- Evidence labels: `VERIFIED` = command executed locally with the stated outcome; `FAILED` = executed and failed (none at final verification); `NOT_EXECUTED` = not run or not available.

| Check | Outcome |
| --- | --- |
| Formatting: `cargo fmt --all -- --check` | VERIFIED (pass) |
| Lints: `cargo clippy --all-targets --all-features -- -D warnings` | VERIFIED (pass) |
| Tests: `cargo test --all-targets --all-features` | VERIFIED (14 passed, 0 failed) |
| GitHub Actions CI on `ubuntu-latest` | VERIFIED (run 50700505860 passed for revision `59fe1568bc6171b29e2cf389d3898dd606a5a5db`) |
| Windows builds/tests | NOT_EXECUTED (no Windows runner configured) |

## Known limitations and non-claims

- Agents are modeled as in-process supervised tasks; OS process/container isolation and live provider inference are not implemented here.
- The host platform and Linux CI were exercised; Windows and other non-host platforms are NOT_EXECUTED.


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
