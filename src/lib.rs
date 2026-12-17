#![forbid(unsafe_code)]

#[derive(Default)]
pub struct Session {
    cancelled: bool,
    views: usize,
}

impl Session {
    pub fn attach(&mut self) { self.views += 1 }
    pub fn detach(&mut self) { self.views = self.views.saturating_sub(1) }
    pub fn cancel(&mut self) { self.cancelled = true }
    pub fn active(&self) -> bool { !self.cancelled }
    pub fn views(&self) -> usize { self.views }
}

#[test]
fn detaching_does_not_cancel() {
    let mut session = Session::default();
    session.attach();
    session.detach();
    assert!(session.active());
    assert_eq!(session.views(), 0);
    session.cancel();
    session.attach();
    assert!(!session.active());
}
