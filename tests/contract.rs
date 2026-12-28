//! External contract tests for the session lifecycle.
//!
//! A `Session` tracks two independent facts: cancellation (a latching
//! boolean) and attached views (a saturating counter). These tests pin both
//! behaviours and their interaction from outside the crate.

use atto_agent::Session;

#[test]
fn fresh_session_is_active_and_unviewed() {
    let session = Session::default();
    assert!(session.active());
    assert_eq!(session.views(), 0);
}

#[test]
fn attach_and_detach_balance_views() {
    let mut session = Session::default();
    for expected in 1..=5 {
        session.attach();
        assert_eq!(session.views(), expected);
    }
    for expected in (1..=5).rev() {
        session.detach();
        assert_eq!(session.views(), expected - 1);
    }
}

#[test]
fn detach_below_zero_saturates() {
    let mut session = Session::default();
    session.detach(); // no matching attach
    assert_eq!(session.views(), 0);
    session.detach();
    session.detach();
    assert_eq!(session.views(), 0);
}

#[test]
fn detach_does_not_cancel() {
    let mut session = Session::default();
    session.attach();
    session.detach();
    assert!(session.active());
}

#[test]
fn cancel_is_idempotent_and_persists() {
    let mut session = Session::default();
    session.cancel();
    session.cancel();
    session.cancel();
    assert!(!session.active());
}

#[test]
fn reattach_after_cancel_does_not_revive() {
    let mut session = Session::default();
    session.cancel();
    session.attach();
    assert!(!session.active());
    assert_eq!(session.views(), 1);
}

#[test]
fn active_tracks_cancel_not_views() {
    let mut session = Session::default();
    session.attach();
    session.attach();
    assert!(session.active(), "views do not decide activity");
    session.detach();
    assert!(session.active());
    session.cancel();
    assert!(!session.active(), "views do not un-cancel");
    session.attach();
    assert!(!session.active());
}
