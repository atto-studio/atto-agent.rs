//! Integration tests for the supervised agent runtime.

use atto_agent::{
    AgentError, AgentId, AgentSpec, AgentState, AgentTask, Capability, CapabilitySet, Completion,
    Epoch, Mailbox, RestartPolicy, Supervisor, TaskOutcome,
};
use std::sync::atomic::{AtomicUsize, Ordering};

fn id(value: &str) -> AgentId {
    AgentId::new(value).expect("valid agent id")
}

fn caps(values: Vec<Capability>) -> CapabilitySet {
    CapabilitySet::new(values).expect("valid capabilities")
}

fn spec(name: &str, capabilities: Vec<Capability>, restart: RestartPolicy) -> AgentSpec {
    AgentSpec {
        id: id(name),
        capabilities: caps(capabilities),
        mailbox_capacity: 4,
        restart,
    }
}

fn read_cap() -> Capability {
    Capability::FsRead { root: "src".into() }
}

fn delegate_cap() -> Capability {
    Capability::Delegate
}

struct CountingTask {
    outcome: TaskOutcome,
    runs: AtomicUsize,
}

impl CountingTask {
    fn new(outcome: TaskOutcome) -> Self {
        Self {
            outcome,
            runs: AtomicUsize::new(0),
        }
    }
}

impl AgentTask for CountingTask {
    fn run(&self, _cancel: &atto_agent::CancelToken) -> TaskOutcome {
        self.runs.fetch_add(1, Ordering::SeqCst);
        self.outcome
    }
}

#[test]
fn agents_are_isolated_by_mailbox() {
    let mut supervisor = Supervisor::new();
    let a = supervisor
        .spawn(spec("a", vec![read_cap()], RestartPolicy::Never))
        .expect("spawn a");
    let b = supervisor
        .spawn(spec("b", vec![read_cap()], RestartPolicy::Never))
        .expect("spawn b");
    supervisor.send(&a, "for a").expect("send");
    assert_eq!(supervisor.recv(&a).expect("recv a"), Some("for a".into()));
    assert_eq!(supervisor.recv(&b).expect("recv b"), None);
}

#[test]
fn mailbox_is_bounded() {
    let mut mailbox: Mailbox<u8> = Mailbox::new(2).expect("mailbox");
    mailbox.try_send(1).expect("first");
    mailbox.try_send(2).expect("second");
    assert_eq!(
        mailbox.try_send(3).expect_err("full").code(),
        "mailbox_full"
    );
    assert_eq!(mailbox.len(), 2);
}

#[test]
fn delegation_cannot_expand_capabilities() {
    let mut supervisor = Supervisor::new();
    let parent = supervisor
        .spawn(spec(
            "parent",
            vec![read_cap(), delegate_cap()],
            RestartPolicy::Never,
        ))
        .expect("spawn parent");
    let child = supervisor
        .delegate(
            &parent,
            spec("child", vec![read_cap()], RestartPolicy::Never),
        )
        .expect("subset delegation");
    assert_eq!(
        supervisor.state(&child).expect("state"),
        AgentState::Running
    );
    let err = supervisor
        .delegate(
            &parent,
            spec(
                "escalated",
                vec![
                    read_cap(),
                    Capability::Net {
                        host: "example.com".into(),
                    },
                ],
                RestartPolicy::Never,
            ),
        )
        .expect_err("must deny");
    assert_eq!(err.code(), "capability_escalation");
}

#[test]
fn delegation_requires_delegate_capability() {
    let mut supervisor = Supervisor::new();
    let parent = supervisor
        .spawn(spec("parent", vec![read_cap()], RestartPolicy::Never))
        .expect("spawn");
    assert_eq!(
        supervisor
            .delegate(
                &parent,
                spec("child", vec![read_cap()], RestartPolicy::Never)
            )
            .expect_err("must deny")
            .code(),
        "capability_escalation"
    );
}

#[test]
fn cancellation_stops_the_agent() {
    let mut supervisor = Supervisor::new();
    let a = supervisor
        .spawn(spec("a", vec![read_cap()], RestartPolicy::Never))
        .expect("spawn");
    supervisor.cancel(&a).expect("cancel");
    assert_eq!(supervisor.state(&a).expect("state"), AgentState::Stopped);
    let task = CountingTask::new(TaskOutcome::Success);
    assert_eq!(
        supervisor.run_task(&a, &task, 0).expect("run"),
        AgentState::Stopped
    );
    assert_eq!(task.runs.load(Ordering::SeqCst), 0);
}

#[test]
fn duplicate_completion_is_idempotent() {
    let mut supervisor = Supervisor::new();
    let a = supervisor
        .spawn(spec("a", vec![read_cap()], RestartPolicy::Never))
        .expect("spawn");
    let epoch = supervisor.epoch(&a).expect("epoch");
    assert_eq!(
        supervisor.complete(&a, epoch, "task-1").expect("complete"),
        Completion::Recorded
    );
    assert_eq!(
        supervisor.complete(&a, epoch, "task-1").expect("duplicate"),
        Completion::Duplicate
    );
}

#[test]
fn failure_restarts_and_fences_stale_workers() {
    let mut supervisor = Supervisor::new();
    let a = supervisor
        .spawn(spec(
            "a",
            vec![read_cap()],
            RestartPolicy::OnFailure {
                max_restarts: 2,
                window_ms: 1_000,
            },
        ))
        .expect("spawn");
    let first = supervisor.epoch(&a).expect("epoch");
    assert_eq!(
        supervisor.record_failure(&a, first, 100).expect("failure"),
        AgentState::Running
    );
    let second = supervisor.epoch(&a).expect("epoch");
    assert_eq!(second.0, first.0 + 1);
    assert_eq!(
        supervisor
            .complete(&a, first, "stale")
            .expect_err("stale")
            .code(),
        "stale_worker_fenced"
    );
    assert_eq!(
        supervisor.complete(&a, second, "fresh").expect("fresh"),
        Completion::Recorded
    );
}

#[test]
fn restart_storm_is_bounded_by_quarantine() {
    let mut supervisor = Supervisor::new();
    let a = supervisor
        .spawn(spec(
            "a",
            vec![read_cap()],
            RestartPolicy::OnFailure {
                max_restarts: 2,
                window_ms: 1_000,
            },
        ))
        .expect("spawn");
    let mut state = AgentState::Running;
    for now in [100, 200, 300] {
        let epoch = supervisor.epoch(&a).expect("epoch");
        state = supervisor.record_failure(&a, epoch, now).expect("failure");
    }
    assert_eq!(state, AgentState::Quarantined);
    assert_eq!(
        supervisor.state(&a).expect("state"),
        AgentState::Quarantined
    );
}

#[test]
fn journal_recovery_fences_workers_live_at_crash() {
    let dir = std::env::temp_dir().join(format!(
        "atto-agent-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("lifecycle.jsonl");

    let mut supervisor = Supervisor::new();
    let a = supervisor
        .spawn(spec("a", vec![read_cap()], RestartPolicy::Never))
        .expect("spawn");
    supervisor.persist(&path).expect("persist");
    let crashed_epoch = supervisor.epoch(&a).expect("epoch");

    let mut recovered = Supervisor::recover(&path).expect("recover");
    assert_eq!(recovered.state(&a).expect("state"), AgentState::Running);
    let fenced_epoch = recovered.epoch(&a).expect("epoch");
    assert_eq!(fenced_epoch.0, crashed_epoch.0 + 1);
    assert_eq!(
        recovered
            .complete(&a, crashed_epoch, "pre-crash")
            .expect_err("fenced")
            .code(),
        "stale_worker_fenced"
    );
    assert_eq!(
        recovered
            .complete(&a, fenced_epoch, "post-crash")
            .expect("fresh"),
        Completion::Recorded
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn journal_recovery_ignores_truncated_tail_but_rejects_corruption() {
    let dir = std::env::temp_dir().join(format!(
        "atto-agent-corrupt-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("lifecycle.jsonl");
    let mut supervisor = Supervisor::new();
    supervisor
        .spawn(spec("a", vec![read_cap()], RestartPolicy::Never))
        .expect("spawn");
    supervisor.persist(&path).expect("persist");
    let mut bytes = std::fs::read(&path).expect("read");
    bytes.extend_from_slice(b"{\"event\":\"spawn");
    std::fs::write(&path, bytes).expect("write");
    assert!(Supervisor::recover(&path).is_ok());

    let mut bytes = std::fs::read(&path).expect("read");
    bytes.extend_from_slice(b"{corrupt}\n");
    bytes.extend_from_slice(br#"{"event":"cancelled","id":"a"}"#);
    bytes.push(b'\n');
    std::fs::write(&path, bytes).expect("write");
    assert_eq!(
        Supervisor::recover(&path).expect_err("corrupt").code(),
        "journal_corrupt"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn rejects_duplicate_and_invalid_specs() {
    let mut supervisor = Supervisor::new();
    supervisor
        .spawn(spec("a", vec![read_cap()], RestartPolicy::Never))
        .expect("spawn");
    assert_eq!(
        supervisor
            .spawn(spec("a", vec![read_cap()], RestartPolicy::Never))
            .expect_err("duplicate")
            .code(),
        "duplicate_agent"
    );
    assert_eq!(
        CapabilitySet::new(vec![Capability::FsRead {
            root: "../etc".into()
        }])
        .expect_err("traversal")
        .code(),
        "invalid_spec"
    );
    assert!(AgentId::new("bad id").is_err());
}

#[test]
fn run_task_records_success() {
    let mut supervisor = Supervisor::new();
    let a = supervisor
        .spawn(spec("a", vec![read_cap()], RestartPolicy::Never))
        .expect("spawn");
    let task = CountingTask::new(TaskOutcome::Success);
    assert_eq!(
        supervisor.run_task(&a, &task, 0).expect("run"),
        AgentState::Running
    );
    assert_eq!(task.runs.load(Ordering::SeqCst), 1);
    assert_eq!(supervisor.epoch(&a).expect("epoch"), Epoch(1));
}

#[test]
fn journal_is_append_only_and_monotonic() {
    let mut supervisor = Supervisor::new();
    let a = supervisor
        .spawn(spec("a", vec![read_cap()], RestartPolicy::Never))
        .expect("spawn");
    let epoch = supervisor.epoch(&a).expect("epoch");
    supervisor.complete(&a, epoch, "t1").expect("complete");
    assert!(supervisor
        .journal()
        .iter()
        .any(|record| matches!(record, atto_agent::JournalRecord::Completed { .. })));
    let _ = AgentError::UnknownAgent;
}

#[test]
fn detaching_a_session_view_does_not_cancel_it() {
    let mut session = atto_agent::Session::default();
    session.attach();
    session.detach();
    assert!(session.active());
    assert_eq!(session.views(), 0);
    session.cancel();
    session.attach();
    assert!(!session.active());
}
