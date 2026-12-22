//! Additive contract tests: identifier/capability/spec boundaries and
//! session/cancel-token behaviour not covered by `tests/agent.rs`.
//! Public API only.

use atto_agent::{
    AgentError, AgentId, AgentSpec, AgentState, Capability, CapabilitySet, Epoch, Mailbox,
    RestartPolicy, Session, Supervisor, MAX_CAPABILITIES, MAX_MAILBOX_CAPACITY,
};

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

fn code(err: AgentError) -> &'static str {
    err.code()
}

#[test]
fn agent_id_boundaries_are_exact() {
    assert!(AgentId::new("a".repeat(64)).is_ok());
    assert_eq!(
        code(AgentId::new("a".repeat(65)).expect_err("65")),
        "invalid_spec"
    );
    assert!(AgentId::new("").is_err());
    assert!(AgentId::new("has space").is_err());
    assert!(AgentId::new("slash/name").is_err());
    assert!(AgentId::new("café").is_err());
    assert!(AgentId::new("a.b_c:d-e").is_ok());
    assert_eq!(id("agent-1").to_string(), "agent-1");
    assert_eq!(String::from(id("agent-1")), "agent-1");
    assert_eq!(
        AgentId::try_from("agent-1".to_owned())
            .expect("try_from")
            .as_str(),
        "agent-1"
    );
    assert!(AgentId::try_from(String::new()).is_err());
}

#[test]
fn capability_validation_rejects_traversal_and_bad_hosts() {
    for bad in [
        Capability::FsRead {
            root: String::new(),
        },
        Capability::FsRead {
            root: "../escape".into(),
        },
        Capability::FsWrite {
            root: "/absolute".into(),
        },
        Capability::Exec {
            program: "a/../b".into(),
        },
        Capability::Net {
            host: String::new(),
        },
        Capability::Net {
            host: "bad host".into(),
        },
        Capability::Net {
            host: "a".repeat(254),
        },
    ] {
        assert_eq!(
            code(CapabilitySet::new(vec![bad]).expect_err("bad capability")),
            "invalid_spec"
        );
    }
    assert!(CapabilitySet::new(vec![Capability::Net {
        host: "a".repeat(253)
    }])
    .is_ok());
    assert!(CapabilitySet::new(vec![Capability::FsRead { root: "src".into() }]).is_ok());
    // Duplicates and the capability cap are rejected.
    let dup = Capability::FsRead { root: "src".into() };
    assert!(CapabilitySet::new(vec![dup.clone(), dup]).is_err());
    let many: Vec<Capability> = (0..=MAX_CAPABILITIES)
        .map(|i| Capability::FsRead {
            root: format!("r{i}"),
        })
        .collect();
    assert!(CapabilitySet::new(many).is_err());
    let at_cap: Vec<Capability> = (0..MAX_CAPABILITIES)
        .map(|i| Capability::FsRead {
            root: format!("r{i}"),
        })
        .collect();
    assert!(CapabilitySet::new(at_cap).is_ok());
}

#[test]
fn spec_validation_boundaries() {
    let mut bad = spec("a", vec![], RestartPolicy::Never);
    bad.mailbox_capacity = 0;
    assert_eq!(code(bad.validate().expect_err("zero")), "invalid_spec");
    bad.mailbox_capacity = MAX_MAILBOX_CAPACITY + 1;
    assert!(bad.validate().is_err());
    bad.mailbox_capacity = MAX_MAILBOX_CAPACITY;
    bad.validate().expect("max capacity");
    for restart in [
        RestartPolicy::OnFailure {
            max_restarts: 0,
            window_ms: 1,
        },
        RestartPolicy::OnFailure {
            max_restarts: 65,
            window_ms: 1,
        },
        RestartPolicy::OnFailure {
            max_restarts: 1,
            window_ms: 0,
        },
    ] {
        let mut s = spec("a", vec![], restart);
        s.mailbox_capacity = 1;
        assert!(s.validate().is_err(), "{restart:?}");
    }
    let mut ok = spec(
        "a",
        vec![],
        RestartPolicy::OnFailure {
            max_restarts: 64,
            window_ms: 1,
        },
    );
    ok.mailbox_capacity = 1;
    ok.validate().expect("max restarts");
}

#[test]
fn mailbox_capacity_boundaries_and_fifo_order() {
    assert!(Mailbox::<u8>::new(0).is_err());
    assert!(Mailbox::<u8>::new(MAX_MAILBOX_CAPACITY + 1).is_err());
    let mut mailbox: Mailbox<u8> = Mailbox::new(2).expect("mailbox");
    assert!(mailbox.is_empty());
    mailbox.try_send(1).expect("first");
    mailbox.try_send(2).expect("second");
    assert_eq!(mailbox.len(), 2);
    assert!(!mailbox.is_empty());
    assert_eq!(mailbox.recv(), Some(1));
    assert_eq!(mailbox.recv(), Some(2));
    assert_eq!(mailbox.recv(), None);
    assert!(mailbox.is_empty());
}

#[test]
fn session_views_and_cancel_token_are_independent() {
    let mut session = Session::default();
    // active() tracks cancellation only, not view count.
    assert!(session.active());
    assert_eq!(session.views(), 0);
    session.attach();
    session.attach();
    assert!(session.active());
    assert_eq!(session.views(), 2);
    session.detach();
    assert!(session.active());
    assert_eq!(session.views(), 1);
    session.detach();
    // Zero views does not cancel.
    assert!(session.active());
    // Detaching past zero is a no-op, not an underflow.
    session.detach();
    assert_eq!(session.views(), 0);
    session.cancel();
    assert!(!session.active());

    let token = atto_agent::CancelToken::new();
    assert!(!token.is_cancelled());
    token.cancel();
    token.cancel();
    assert!(token.is_cancelled());
}

#[test]
fn supervisor_rejects_unknown_agents_and_duplicate_spawns() {
    let mut supervisor = Supervisor::new();
    let ghost = id("ghost");
    assert_eq!(
        code(supervisor.state(&ghost).expect_err("unknown")),
        "unknown_agent"
    );
    assert_eq!(
        code(supervisor.epoch(&ghost).expect_err("unknown")),
        "unknown_agent"
    );
    assert_eq!(
        code(supervisor.cancel(&ghost).expect_err("unknown")),
        "unknown_agent"
    );
    assert_eq!(
        code(supervisor.send(&ghost, "hi").expect_err("unknown")),
        "unknown_agent"
    );
    assert_eq!(
        code(supervisor.recv(&ghost).expect_err("unknown")),
        "unknown_agent"
    );

    let spawned = supervisor
        .spawn(spec("a", vec![], RestartPolicy::Never))
        .expect("spawn");
    assert_eq!(
        supervisor.state(&spawned).expect("state"),
        AgentState::Running
    );
    assert_eq!(supervisor.epoch(&spawned).expect("epoch"), Epoch(1));
    assert!(supervisor
        .spawn(spec("a", vec![], RestartPolicy::Never))
        .is_err());
    supervisor.cancel(&spawned).expect("cancel");
    assert_eq!(
        supervisor.state(&spawned).expect("state"),
        AgentState::Stopped
    );
}
