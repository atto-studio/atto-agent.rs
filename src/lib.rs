//! Concurrent agent runtime for [Atto Studio](https://github.com/atto-studio).
//!
//! Owns agent lifecycle and supervision, not provider inference. The runtime
//! enforces capability narrowing on delegation, bounds mailboxes, fences stale
//! workers with epochs, bounds restart storms and journals lifecycle events so
//! state can be recovered after a crash.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Maximum mailbox capacity.
pub const MAX_MAILBOX_CAPACITY: usize = 1024;
/// Maximum capabilities per agent.
pub const MAX_CAPABILITIES: usize = 64;
/// Maximum agents per supervisor.
pub const MAX_AGENTS: usize = 1024;

/// Remote-client attachment state for a session.
///
/// `Session` tracks attached views independently of irreversible cancellation.
/// It runs no background tasks; the full supervision runtime is [`Supervisor`].
#[derive(Debug, Default, Clone)]
pub struct Session {
    cancelled: bool,
    views: usize,
}

impl Session {
    /// Attach a view to the session.
    pub fn attach(&mut self) {
        self.views = self.views.saturating_add(1);
    }

    /// Detach a view without cancelling the session.
    pub fn detach(&mut self) {
        self.views = self.views.saturating_sub(1);
    }

    /// Mark the session cancelled. Cancellation is irreversible.
    pub fn cancel(&mut self) {
        self.cancelled = true;
    }

    /// Whether the session has not been cancelled.
    #[must_use]
    pub fn active(&self) -> bool {
        !self.cancelled
    }

    /// Number of attached views.
    #[must_use]
    pub fn views(&self) -> usize {
        self.views
    }
}

/// Cooperative cancellation token.
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    cancelled: Arc<AtomicBool>,
}

impl CancelToken {
    /// Create a token.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Request cancellation.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    /// Whether cancellation was requested.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// Validated agent identifier.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AgentId(String);

impl AgentId {
    /// Validate and construct an agent identifier.
    pub fn new(value: impl Into<String>) -> Result<Self, AgentError> {
        let value = value.into();
        if value.is_empty()
            || value.len() > 64
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
        {
            return Err(AgentError::InvalidSpec);
        }
        Ok(Self(value))
    }

    /// Borrow as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for AgentId {
    type Error = AgentError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<AgentId> for String {
    fn from(value: AgentId) -> Self {
        value.0
    }
}

impl fmt::Display for AgentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A capability granted to an agent.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Capability {
    /// Read below a workspace-relative root.
    FsRead {
        /// Root path without traversal.
        root: String,
    },
    /// Write below a workspace-relative root.
    FsWrite {
        /// Root path without traversal.
        root: String,
    },
    /// Execute an allowlisted program.
    Exec {
        /// Program name.
        program: String,
    },
    /// Network access to one host.
    Net {
        /// Host name.
        host: String,
    },
    /// Permission to delegate.
    Delegate,
}

impl Capability {
    fn validate(&self) -> Result<(), AgentError> {
        let safe = |value: &str, max: usize| {
            !value.is_empty()
                && value.len() <= max
                && !value.chars().any(char::is_control)
                && !value.split(['/', '\\']).any(|part| part == "..")
                && !value.starts_with('/')
        };
        match self {
            Self::FsRead { root } | Self::FsWrite { root } if !safe(root, 512) => {
                Err(AgentError::InvalidSpec)
            }
            Self::Exec { program } if !safe(program, 512) => Err(AgentError::InvalidSpec),
            Self::Net { host }
                if host.is_empty()
                    || host.len() > 253
                    || !host
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-')) =>
            {
                Err(AgentError::InvalidSpec)
            }
            _ => Ok(()),
        }
    }
}

/// Validated capability set.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<Capability>", into = "Vec<Capability>")]
pub struct CapabilitySet {
    capabilities: Vec<Capability>,
}

impl CapabilitySet {
    /// Build a set, rejecting invalid or duplicate capabilities.
    pub fn new(capabilities: Vec<Capability>) -> Result<Self, AgentError> {
        if capabilities.len() > MAX_CAPABILITIES {
            return Err(AgentError::InvalidSpec);
        }
        for capability in &capabilities {
            capability.validate()?;
        }
        let mut unique = Vec::new();
        for capability in &capabilities {
            if unique.contains(capability) {
                return Err(AgentError::InvalidSpec);
            }
            unique.push(capability.clone());
        }
        Ok(Self { capabilities })
    }

    /// Borrow capabilities.
    #[must_use]
    pub fn capabilities(&self) -> &[Capability] {
        &self.capabilities
    }

    /// Whether `other` is a subset of this set.
    #[must_use]
    pub fn contains_all(&self, other: &Self) -> bool {
        other
            .capabilities
            .iter()
            .all(|capability| self.capabilities.contains(capability))
    }
}

impl TryFrom<Vec<Capability>> for CapabilitySet {
    type Error = AgentError;

    fn try_from(value: Vec<Capability>) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<CapabilitySet> for Vec<Capability> {
    fn from(value: CapabilitySet) -> Self {
        value.capabilities
    }
}

/// Restart policy for a supervised agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RestartPolicy {
    /// Never restart.
    Never,
    /// Restart on failure up to `max_restarts` inside `window_ms`.
    OnFailure {
        /// Maximum restarts inside the window.
        max_restarts: u32,
        /// Sliding window in milliseconds.
        window_ms: u64,
    },
}

/// Agent lifecycle state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    /// Created but not started.
    Starting,
    /// Running normally.
    Running,
    /// Cancellation requested.
    Cancelling,
    /// Stopped normally.
    Stopped,
    /// Failed and not restartable.
    Failed,
    /// Restart storm detected; requires operator action.
    Quarantined,
}

/// Specification for one agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentSpec {
    /// Stable identity.
    pub id: AgentId,
    /// Capabilities held by the agent.
    pub capabilities: CapabilitySet,
    /// Mailbox capacity.
    pub mailbox_capacity: usize,
    /// Restart policy.
    pub restart: RestartPolicy,
}

impl AgentSpec {
    /// Validate the specification.
    pub fn validate(&self) -> Result<(), AgentError> {
        if self.mailbox_capacity == 0 || self.mailbox_capacity > MAX_MAILBOX_CAPACITY {
            return Err(AgentError::InvalidSpec);
        }
        if let RestartPolicy::OnFailure {
            max_restarts,
            window_ms,
        } = self.restart
        {
            if max_restarts == 0 || max_restarts > 64 || window_ms == 0 {
                return Err(AgentError::InvalidSpec);
            }
        }
        Ok(())
    }
}

/// Bounded mailbox.
#[derive(Debug, Clone)]
pub struct Mailbox<T> {
    capacity: usize,
    queue: VecDeque<T>,
}

impl<T> Mailbox<T> {
    /// Create a mailbox with a validated capacity.
    pub fn new(capacity: usize) -> Result<Self, AgentError> {
        if capacity == 0 || capacity > MAX_MAILBOX_CAPACITY {
            return Err(AgentError::InvalidSpec);
        }
        Ok(Self {
            capacity,
            queue: VecDeque::with_capacity(capacity),
        })
    }

    /// Try to enqueue a message.
    pub fn try_send(&mut self, message: T) -> Result<(), AgentError> {
        if self.queue.len() >= self.capacity {
            return Err(AgentError::MailboxFull);
        }
        self.queue.push_back(message);
        Ok(())
    }

    /// Dequeue the next message.
    pub fn recv(&mut self) -> Option<T> {
        self.queue.pop_front()
    }

    /// Number of queued messages.
    #[must_use]
    pub fn len(&self) -> usize {
        self.queue.len()
    }

    /// Whether the mailbox is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }
}

/// Monotonic worker epoch used to fence stale completions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Epoch(pub u64);

/// Outcome of a supervised task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskOutcome {
    /// The task succeeded.
    Success,
    /// The task failed.
    Failure,
}

/// Work executed by an agent.
pub trait AgentTask {
    /// Run the task, observing cancellation.
    fn run(&self, cancel: &CancelToken) -> TaskOutcome;
}

/// Result of recording a completion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Completion {
    /// Completion recorded.
    Recorded,
    /// The same task already completed for this epoch.
    Duplicate,
}

/// Structured runtime errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentError {
    /// Invalid identifier, capability, mailbox or policy.
    InvalidSpec,
    /// Agent does not exist.
    UnknownAgent,
    /// Agent id already registered.
    DuplicateAgent,
    /// Child capabilities exceed the parent grant.
    CapabilityEscalation,
    /// Mailbox is full.
    MailboxFull,
    /// A completion arrived from a stale worker epoch.
    StaleWorkerFenced {
        /// Current epoch.
        expected: u64,
        /// Observed epoch.
        actual: u64,
    },
    /// Agent limit reached.
    AgentLimit,
    /// Journal I/O failed.
    JournalIo,
    /// Journal is corrupt.
    JournalCorrupt,
}

impl AgentError {
    /// Stable snake_case code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidSpec => "invalid_spec",
            Self::UnknownAgent => "unknown_agent",
            Self::DuplicateAgent => "duplicate_agent",
            Self::CapabilityEscalation => "capability_escalation",
            Self::MailboxFull => "mailbox_full",
            Self::StaleWorkerFenced { .. } => "stale_worker_fenced",
            Self::AgentLimit => "agent_limit",
            Self::JournalIo => "journal_io",
            Self::JournalCorrupt => "journal_corrupt",
        }
    }
}

impl fmt::Display for AgentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidSpec => "invalid agent specification",
            Self::UnknownAgent => "unknown agent",
            Self::DuplicateAgent => "duplicate agent",
            Self::CapabilityEscalation => "capability escalation denied",
            Self::MailboxFull => "mailbox full",
            Self::StaleWorkerFenced { .. } => "stale worker fenced",
            Self::AgentLimit => "agent limit reached",
            Self::JournalIo => "lifecycle journal I/O error",
            Self::JournalCorrupt => "lifecycle journal is corrupt",
        })
    }
}

impl std::error::Error for AgentError {}

/// Lifecycle journal records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
pub enum JournalRecord {
    /// Agent registered.
    Spawned {
        /// Identity.
        id: AgentId,
        /// Capabilities.
        capabilities: CapabilitySet,
        /// Mailbox capacity.
        mailbox_capacity: usize,
        /// Restart policy.
        restart: RestartPolicy,
        /// Initial epoch.
        epoch: u64,
    },
    /// State changed.
    StateChanged {
        /// Identity.
        id: AgentId,
        /// New state.
        state: AgentState,
    },
    /// Epoch advanced.
    EpochAdvanced {
        /// Identity.
        id: AgentId,
        /// New epoch.
        epoch: u64,
    },
    /// A task completed.
    Completed {
        /// Identity.
        id: AgentId,
        /// Worker epoch.
        epoch: u64,
        /// Task identifier.
        task_id: String,
    },
    /// Cancellation recorded.
    Cancelled {
        /// Identity.
        id: AgentId,
    },
}

/// Append a journal record and flush it to disk.
pub fn append_record(path: &std::path::Path, record: &JournalRecord) -> Result<(), AgentError> {
    let line = serde_json::to_vec(record).map_err(|_| AgentError::JournalIo)?;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|_| AgentError::JournalIo)?;
    file.write_all(&line).map_err(|_| AgentError::JournalIo)?;
    file.write_all(b"\n").map_err(|_| AgentError::JournalIo)?;
    file.sync_data().map_err(|_| AgentError::JournalIo)
}

#[derive(Debug)]
struct AgentRecord {
    spec: AgentSpec,
    state: AgentState,
    epoch: Epoch,
    restarts: Vec<u64>,
    mailbox: Mailbox<String>,
    completed: Option<(Epoch, String)>,
    cancel: CancelToken,
}

/// Supervised agent runtime.
#[derive(Debug, Default)]
pub struct Supervisor {
    agents: BTreeMap<AgentId, AgentRecord>,
    journal: Vec<JournalRecord>,
}

impl Supervisor {
    /// Create an empty supervisor.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a root agent.
    pub fn spawn(&mut self, spec: AgentSpec) -> Result<AgentId, AgentError> {
        spec.validate()?;
        if self.agents.contains_key(&spec.id) {
            return Err(AgentError::DuplicateAgent);
        }
        if self.agents.len() >= MAX_AGENTS {
            return Err(AgentError::AgentLimit);
        }
        let id = spec.id.clone();
        let record = AgentRecord {
            mailbox: Mailbox::new(spec.mailbox_capacity)?,
            spec,
            state: AgentState::Running,
            epoch: Epoch(1),
            restarts: Vec::new(),
            completed: None,
            cancel: CancelToken::new(),
        };
        self.journal.push(JournalRecord::Spawned {
            id: id.clone(),
            capabilities: record.spec.capabilities.clone(),
            mailbox_capacity: record.spec.mailbox_capacity,
            restart: record.spec.restart,
            epoch: record.epoch.0,
        });
        self.agents.insert(id.clone(), record);
        Ok(id)
    }

    /// Delegate a child agent. The child capabilities must be a subset of the parent.
    pub fn delegate(&mut self, parent: &AgentId, spec: AgentSpec) -> Result<AgentId, AgentError> {
        spec.validate()?;
        let parent_record = self.agents.get(parent).ok_or(AgentError::UnknownAgent)?;
        if parent_record.state != AgentState::Running {
            return Err(AgentError::InvalidSpec);
        }
        if !parent_record
            .spec
            .capabilities
            .contains_all(&spec.capabilities)
        {
            return Err(AgentError::CapabilityEscalation);
        }
        if !parent_record
            .spec
            .capabilities
            .capabilities()
            .iter()
            .any(|capability| matches!(capability, Capability::Delegate))
        {
            return Err(AgentError::CapabilityEscalation);
        }
        self.spawn(spec)
    }

    /// Send a message to one agent's bounded mailbox.
    pub fn send(&mut self, id: &AgentId, message: impl Into<String>) -> Result<(), AgentError> {
        let record = self.agents.get_mut(id).ok_or(AgentError::UnknownAgent)?;
        if record.state != AgentState::Running {
            return Err(AgentError::InvalidSpec);
        }
        record.mailbox.try_send(message.into())
    }

    /// Receive one message from an agent's mailbox.
    pub fn recv(&mut self, id: &AgentId) -> Result<Option<String>, AgentError> {
        let record = self.agents.get_mut(id).ok_or(AgentError::UnknownAgent)?;
        Ok(record.mailbox.recv())
    }

    /// Current state.
    pub fn state(&self, id: &AgentId) -> Result<AgentState, AgentError> {
        self.agents
            .get(id)
            .map(|record| record.state)
            .ok_or(AgentError::UnknownAgent)
    }

    /// Current epoch.
    pub fn epoch(&self, id: &AgentId) -> Result<Epoch, AgentError> {
        self.agents
            .get(id)
            .map(|record| record.epoch)
            .ok_or(AgentError::UnknownAgent)
    }

    /// Cancel an agent and mark it stopped.
    pub fn cancel(&mut self, id: &AgentId) -> Result<(), AgentError> {
        let record = self.agents.get_mut(id).ok_or(AgentError::UnknownAgent)?;
        record.cancel.cancel();
        record.state = AgentState::Stopped;
        self.journal
            .push(JournalRecord::Cancelled { id: id.clone() });
        self.journal.push(JournalRecord::StateChanged {
            id: id.clone(),
            state: AgentState::Stopped,
        });
        Ok(())
    }

    /// Record a successful completion, fencing stale epochs and deduplicating.
    pub fn complete(
        &mut self,
        id: &AgentId,
        epoch: Epoch,
        task_id: &str,
    ) -> Result<Completion, AgentError> {
        let record = self.agents.get_mut(id).ok_or(AgentError::UnknownAgent)?;
        if epoch != record.epoch {
            return Err(AgentError::StaleWorkerFenced {
                expected: record.epoch.0,
                actual: epoch.0,
            });
        }
        if let Some((completed_epoch, completed_task)) = &record.completed {
            if *completed_epoch == epoch && completed_task == task_id {
                return Ok(Completion::Duplicate);
            }
        }
        record.completed = Some((epoch, task_id.to_string()));
        record.state = AgentState::Running;
        self.journal.push(JournalRecord::Completed {
            id: id.clone(),
            epoch: epoch.0,
            task_id: task_id.to_string(),
        });
        Ok(Completion::Recorded)
    }

    /// Record a failure and apply the restart policy. Returns the new state.
    pub fn record_failure(
        &mut self,
        id: &AgentId,
        epoch: Epoch,
        now_ms: u64,
    ) -> Result<AgentState, AgentError> {
        let record = self.agents.get_mut(id).ok_or(AgentError::UnknownAgent)?;
        if epoch != record.epoch {
            return Err(AgentError::StaleWorkerFenced {
                expected: record.epoch.0,
                actual: epoch.0,
            });
        }
        let next_state = match record.spec.restart {
            RestartPolicy::Never => AgentState::Failed,
            RestartPolicy::OnFailure {
                max_restarts,
                window_ms,
            } => {
                record
                    .restarts
                    .retain(|at| now_ms.saturating_sub(*at) <= window_ms);
                if record.restarts.len() >= max_restarts as usize {
                    AgentState::Quarantined
                } else {
                    record.restarts.push(now_ms);
                    record.epoch = Epoch(record.epoch.0.saturating_add(1));
                    record.completed = None;
                    record.cancel = CancelToken::new();
                    self.journal.push(JournalRecord::EpochAdvanced {
                        id: id.clone(),
                        epoch: record.epoch.0,
                    });
                    AgentState::Running
                }
            }
        };
        record.state = next_state;
        self.journal.push(JournalRecord::StateChanged {
            id: id.clone(),
            state: next_state,
        });
        Ok(next_state)
    }

    /// Run a task for an agent and apply completion/failure handling.
    pub fn run_task(
        &mut self,
        id: &AgentId,
        task: &dyn AgentTask,
        now_ms: u64,
    ) -> Result<AgentState, AgentError> {
        let (epoch, cancel) = {
            let record = self.agents.get(id).ok_or(AgentError::UnknownAgent)?;
            if record.state != AgentState::Running {
                return Ok(record.state);
            }
            (record.epoch, record.cancel.clone())
        };
        match task.run(&cancel) {
            TaskOutcome::Success => {
                self.complete(id, epoch, "task")?;
                self.state(id)
            }
            TaskOutcome::Failure => self.record_failure(id, epoch, now_ms),
        }
    }

    /// Persist all journal records appended so far to `path` (one line each).
    pub fn persist(&self, path: &std::path::Path) -> Result<(), AgentError> {
        let mut file = std::fs::File::create(path).map_err(|_| AgentError::JournalIo)?;
        for record in &self.journal {
            let line = serde_json::to_vec(record).map_err(|_| AgentError::JournalIo)?;
            file.write_all(&line).map_err(|_| AgentError::JournalIo)?;
            file.write_all(b"\n").map_err(|_| AgentError::JournalIo)?;
        }
        file.sync_data().map_err(|_| AgentError::JournalIo)
    }

    /// Recover state from a journal. Running agents are fenced by advancing their
    /// epoch, so workers that were live at crash time cannot complete afterwards.
    pub fn recover(path: &std::path::Path) -> Result<Self, AgentError> {
        let bytes = std::fs::read(path).map_err(|_| AgentError::JournalIo)?;
        let text = String::from_utf8(bytes).map_err(|_| AgentError::JournalCorrupt)?;
        let lines: Vec<&str> = text.lines().collect();
        let mut supervisor = Self::new();
        for (index, line) in lines.iter().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<JournalRecord>(line) {
                Ok(record) => supervisor.apply_recovered(record)?,
                Err(_) if index + 1 == lines.len() => break,
                Err(_) => return Err(AgentError::JournalCorrupt),
            }
        }
        for record in supervisor.agents.values_mut() {
            if record.state == AgentState::Running {
                record.epoch = Epoch(record.epoch.0.saturating_add(1));
                record.cancel = CancelToken::new();
            }
        }
        Ok(supervisor)
    }

    fn apply_recovered(&mut self, record: JournalRecord) -> Result<(), AgentError> {
        match record {
            JournalRecord::Spawned {
                id,
                capabilities,
                mailbox_capacity,
                restart,
                epoch,
            } => {
                let spec = AgentSpec {
                    id: id.clone(),
                    capabilities,
                    mailbox_capacity,
                    restart,
                };
                spec.validate()?;
                self.agents.insert(
                    id,
                    AgentRecord {
                        mailbox: Mailbox::new(mailbox_capacity)?,
                        spec,
                        state: AgentState::Running,
                        epoch: Epoch(epoch),
                        restarts: Vec::new(),
                        completed: None,
                        cancel: CancelToken::new(),
                    },
                );
            }
            JournalRecord::StateChanged { id, state } => {
                if let Some(record) = self.agents.get_mut(&id) {
                    record.state = state;
                }
            }
            JournalRecord::EpochAdvanced { id, epoch } => {
                if let Some(record) = self.agents.get_mut(&id) {
                    record.epoch = Epoch(epoch);
                }
            }
            JournalRecord::Completed { id, epoch, task_id } => {
                if let Some(record) = self.agents.get_mut(&id) {
                    record.completed = Some((Epoch(epoch), task_id));
                }
            }
            JournalRecord::Cancelled { id } => {
                if let Some(record) = self.agents.get_mut(&id) {
                    record.cancel.cancel();
                    record.state = AgentState::Stopped;
                }
            }
        }
        Ok(())
    }

    /// Journal records recorded so far.
    #[must_use]
    pub fn journal(&self) -> &[JournalRecord] {
        &self.journal
    }
}
