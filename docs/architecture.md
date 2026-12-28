# atto-agent.rs architecture

Status: design notes for the current prototype. The README remains the
authority on scope.

## Role in the workspace

The agent crate is standalone: no workspace dependencies. It owns the session
lifecycle facts that the harness and the future host shell both need — is a
session still running, and how many views are attached to it.

## The type

```rust
#[derive(Default)]
pub struct Session {
    cancelled: bool,
    views: usize,
}
```

Two independent facts, two independent behaviours:

| Method | Effect |
|---|---|
| `attach` | `views += 1` |
| `detach` | `views = views.saturating_sub(1)` — saturates at zero |
| `cancel` | `cancelled = true` — latching, idempotent |
| `active` | `!cancelled` — views never influence activity |
| `views` | current attach count |

## Why these semantics

- **`detach` saturates instead of panicking.** A UI that fires duplicate
  close events must not poison the session; the count simply stops at zero.
- **`cancel` latches.** Cancellation is a decision, not a state that can be
  undone by attaching another view. Re-attach after cancel is legal (views
  track again) but the session stays inactive.
- **Activity is orthogonal to views.** A session with zero views is still
  active (it may be running headless); a session with five views is inactive
  once cancelled. `tests/contract.rs` pins this orthogonality in both
  directions.
- **`Default` derives a live, unviewed session** — the natural starting
  state, and what `Session::default()` gives the integration tests.

## Design rules

- **No dependencies, no I/O, no threads.** The crate is a state record;
  concurrency policy (who may cancel, when views may attach) belongs to the
  host.
- **Plain integers, no overflow surprises.** `views` is `usize` with
  saturating decrement; increment overflow is the host's problem only after
  `usize::MAX` concurrent views.

## Consumers

- `atto-harness.rs` — reads `session.active()` as the `active` parameter of
  `propose`.
- `atto-studio-integration.rs` — drives full sessions with attach/detach/
  cancel transitions.