use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::detect::{Agent, AgentDetection, AgentState};
use crate::events::AppEvent;
use crate::layout::PaneId;

use super::terminal::PaneTerminal;

const QUESTION_FOREGROUND_RECHECK: Duration = Duration::from_secs(1);
const QUESTION_UNIDENTIFIED_RECHECK: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct QuestionOwner {
    pid: u32,
    start_token: u64,
}

#[derive(Default)]
struct PendingQuestionAdmission {
    session_generation: Option<u64>,
    owner: Option<QuestionOwner>,
    awaiting_clear: bool,
}

impl PendingQuestionAdmission {
    fn observe_session(&mut self, generation: u64) {
        // A new session can inherit the previous session's still-visible controls.
        if self.session_generation.map_or(generation > 1, |previous| {
            previous != generation && (previous != 0 || generation > 1)
        }) {
            self.awaiting_clear = true;
        }
        self.session_generation = Some(generation);
    }

    fn observe(&mut self, generation: u64, owner: Option<QuestionOwner>, candidate: bool) -> bool {
        self.observe_session(generation);
        let Some(owner) = owner else {
            return false;
        };
        if self.owner.is_some_and(|previous| previous != owner) {
            self.awaiting_clear = true;
        }
        self.owner = Some(owner);
        if !candidate {
            self.awaiting_clear = false;
            return false;
        }
        !self.awaiting_clear
    }
}

#[derive(Default)]
struct QuestionOwnerCache {
    checked_at: Option<Instant>,
    owner: Option<QuestionOwner>,
    unidentified_group: Option<(u32, Instant)>,
}

impl QuestionOwnerCache {
    fn probe_due(&self, now: Instant) -> bool {
        self.checked_at
            .is_none_or(|checked| now.duration_since(checked) >= QUESTION_FOREGROUND_RECHECK)
    }

    fn clear(&mut self) {
        self.checked_at = None;
        self.owner = None;
        self.unidentified_group = None;
    }

    fn unidentified_group_to_skip(&self, now: Instant) -> Option<u32> {
        self.unidentified_group
            .filter(|(_, checked)| now.duration_since(*checked) < QUESTION_UNIDENTIFIED_RECHECK)
            .map(|(group, _)| group)
    }

    fn record_probe(
        &mut self,
        observation: QuestionForegroundObservation,
        now: Instant,
    ) -> Option<QuestionOwner> {
        match observation {
            QuestionForegroundObservation::Owner(owner) => {
                self.unidentified_group = None;
                Some(owner)
            }
            QuestionForegroundObservation::Unknown {
                group,
                attempted_discovery,
            } => {
                if attempted_discovery {
                    self.unidentified_group = group.map(|group| (group, now));
                }
                None
            }
        }
    }
}

enum QuestionForegroundObservation {
    Owner(QuestionOwner),
    Unknown {
        group: Option<u32>,
        attempted_discovery: bool,
    },
}

fn question_foreground_owner(
    shell_pid: u32,
    previous: Option<QuestionOwner>,
    unidentified_group_to_skip: Option<u32>,
) -> QuestionForegroundObservation {
    question_foreground_owner_with(
        shell_pid,
        previous,
        unidentified_group_to_skip,
        crate::detect::foreground_process_group_id,
        crate::platform::live_pane_process_group,
        |shell_pid, foreground| {
            let probe = super::probe_foreground_process(shell_pid, Some(foreground));
            probe
                .agent_pid
                .filter(|_| probe.agent == Some(Agent::Codex))
                .and_then(|pid| {
                    crate::platform::process_start_token(pid)
                        .map(|start_token| QuestionOwner { pid, start_token })
                })
        },
    )
}

fn question_foreground_owner_with(
    shell_pid: u32,
    previous: Option<QuestionOwner>,
    unidentified_group_to_skip: Option<u32>,
    foreground_group: impl Fn(u32) -> Option<u32>,
    live_group: impl Fn(u32, u32, u64) -> Option<u32>,
    discover_owner: impl FnOnce(u32, u32) -> Option<QuestionOwner>,
) -> QuestionForegroundObservation {
    let Some(foreground) = foreground_group(shell_pid) else {
        return QuestionForegroundObservation::Unknown {
            group: None,
            attempted_discovery: false,
        };
    };
    if let Some(owner) = previous.filter(|owner| {
        live_group(shell_pid, owner.pid, owner.start_token) == Some(foreground)
            && foreground_group(shell_pid) == Some(foreground)
    }) {
        return QuestionForegroundObservation::Owner(owner);
    }
    if unidentified_group_to_skip == Some(foreground) {
        return QuestionForegroundObservation::Unknown {
            group: Some(foreground),
            attempted_discovery: false,
        };
    }
    let owner = discover_owner(shell_pid, foreground).filter(|owner| {
        live_group(shell_pid, owner.pid, owner.start_token) == Some(foreground)
            && foreground_group(shell_pid) == Some(foreground)
    });
    match owner {
        Some(owner) => QuestionForegroundObservation::Owner(owner),
        None => QuestionForegroundObservation::Unknown {
            group: Some(foreground),
            attempted_discovery: true,
        },
    }
}

#[derive(Default)]
pub(super) struct PendingQuestionScan {
    revision: Option<u64>,
    candidate: Option<bool>,
    pending: Option<bool>,
    epoch: u64,
    admission: PendingQuestionAdmission,
    foreground: QuestionOwnerCache,
}

impl PendingQuestionScan {
    pub(super) fn invalidate(&mut self) {
        self.revision = None;
    }

    fn needs_foreground(&self, candidate: bool) -> bool {
        candidate || self.admission.awaiting_clear || self.admission.owner.is_some()
    }

    fn record_foreground_owner(&mut self, owner: Option<QuestionOwner>) -> bool {
        let changed = owner.is_some() && self.foreground.owner != owner;
        self.foreground.owner = owner;
        if changed {
            // Cached text can belong to the previously foregrounded process.
            self.revision = None;
            self.candidate = None;
        }
        changed
    }

    fn record_candidate(&mut self, candidate: bool, revision: u64, reusable: bool) {
        if self.candidate.is_some_and(|previous| previous != candidate) {
            // A state transition must not use foreground ownership cached before it.
            self.foreground.checked_at = None;
        }
        self.revision = reusable.then_some(revision);
        self.candidate = Some(candidate);
    }

    async fn publish(
        &mut self,
        events: &tokio::sync::mpsc::Sender<AppEvent>,
        pane_id: PaneId,
        epoch: u64,
        observed_at: Instant,
        pending: bool,
    ) {
        if Some(pending) != self.pending {
            self.pending = Some(pending);
            let _ = events
                .send(AppEvent::PendingQuestionChanged {
                    pane_id,
                    pending,
                    scan_epoch: epoch,
                    observed_at,
                })
                .await;
        }
    }

    pub(super) async fn refresh(
        &mut self,
        terminal: &PaneTerminal,
        content_seq: &AtomicU64,
        detection_content_seq: &AtomicU64,
        events: &tokio::sync::mpsc::Sender<AppEvent>,
        pane_id: PaneId,
        shell_pid: u32,
    ) {
        let epoch = terminal.question_detection_epoch();
        if self.epoch != epoch {
            self.epoch = epoch;
            self.revision = None;
            self.candidate = None;
            self.pending = None;
            self.foreground.clear();
        }
        if !terminal.question_detection_enabled() {
            self.revision = None;
            self.candidate = None;
            self.pending = None;
            self.foreground.clear();
            return;
        }
        let generation = terminal.question_detection_session_generation();
        self.admission.observe_session(generation);
        let revision = detection_content_seq.load(Ordering::Acquire);
        let observed_at = Instant::now();
        let before = content_seq.load(Ordering::Acquire);
        if !before.is_multiple_of(2) {
            return;
        }
        if self.revision != Some(revision) || self.candidate.is_none() {
            let (screen, reusable) = terminal.detection_text_for_cache();
            let after = content_seq.load(Ordering::Acquire);
            if before != after
                || !after.is_multiple_of(2)
                || terminal.question_detection_epoch() != epoch
                || !terminal.question_detection_enabled()
            {
                return;
            }
            let candidate = crate::detect::manifest::has_pending_question(Agent::Codex, &screen);
            self.record_candidate(candidate, revision, reusable);
        }
        let candidate = self.candidate.unwrap_or(false);
        let needs_owner = self.needs_foreground(candidate);
        if needs_owner && self.foreground.probe_due(observed_at) {
            let previous = self.foreground.owner.or(self.admission.owner);
            let unidentified_group_to_skip =
                self.foreground.unidentified_group_to_skip(observed_at);
            self.foreground.checked_at = Some(observed_at);
            let observation = tokio::task::spawn_blocking(move || {
                question_foreground_owner(shell_pid, previous, unidentified_group_to_skip)
            })
            .await
            .unwrap_or(QuestionForegroundObservation::Unknown {
                group: None,
                attempted_discovery: false,
            });
            if terminal.question_detection_epoch() != epoch
                || !terminal.question_detection_enabled()
            {
                self.revision = None;
                return;
            }
            self.foreground.checked_at = Some(Instant::now());
            let owner = self.foreground.record_probe(observation, Instant::now());
            let changed_owner = self.record_foreground_owner(owner);
            if changed_owner {
                self.publish(events, pane_id, epoch, observed_at, false)
                    .await;
                return;
            }
            if content_seq.load(Ordering::Acquire) != before {
                self.revision = None;
                return;
            }
        } else if !needs_owner {
            self.foreground.clear();
        }
        let pending = self
            .admission
            .observe(generation, self.foreground.owner, candidate);
        self.publish(events, pane_id, epoch, observed_at, pending)
            .await;
    }
}

pub(super) const AGENT_PENDING_IDLE_RECHECK: std::time::Duration =
    std::time::Duration::from_millis(100);
const AGENT_PENDING_IDLE_CONFIRMATIONS: u8 = 3;
pub(super) const AGENT_PENDING_IDLE_CAP: std::time::Duration =
    std::time::Duration::from_millis(700);
pub(super) const STABLE_VISIBLE_SIGNAL_REFRESH: std::time::Duration =
    std::time::Duration::from_millis(800);
pub(super) const AGENT_STARTUP_GRACE_WINDOW: std::time::Duration =
    std::time::Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DetectionPublishState {
    pub(super) state: AgentState,
    pub(super) visible_idle: bool,
    pub(super) visible_blocker: bool,
    pub(super) visible_working: bool,
}

#[derive(Debug, Default)]
pub(super) struct PendingIdleConfirmation {
    started_at: Option<std::time::Instant>,
    confirmations: u8,
}

impl PendingIdleConfirmation {
    pub(super) fn active(&self) -> bool {
        self.started_at.is_some()
    }

    pub(super) fn clear(&mut self) {
        self.started_at = None;
        self.confirmations = 0;
    }

    pub(super) fn should_hold_working_to_idle(
        &mut self,
        previous: DetectionPublishState,
        next: DetectionPublishState,
        agent_changed: bool,
        process_exited: bool,
        now: std::time::Instant,
    ) -> bool {
        let is_working_to_plain_idle = previous.state == AgentState::Working
            && next.state == AgentState::Idle
            && !next.visible_idle
            && !next.visible_blocker
            && !agent_changed
            && !process_exited;

        if !is_working_to_plain_idle {
            self.clear();
            return false;
        }

        let Some(started_at) = self.started_at else {
            self.started_at = Some(now);
            self.confirmations = 0;
            return true;
        };

        if now.duration_since(started_at) >= AGENT_PENDING_IDLE_CAP {
            self.clear();
            return false;
        }

        self.confirmations = self.confirmations.saturating_add(1);
        if self.confirmations >= AGENT_PENDING_IDLE_CONFIRMATIONS {
            self.clear();
            return false;
        }

        true
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct IdleScreenScanSkipInput {
    pub(super) state: AgentState,
    pub(super) agent: Option<Agent>,
    pub(super) pending_idle_active: bool,
    pub(super) agent_changed: bool,
    pub(super) process_exited: bool,
    pub(super) current_detection_content_seq: Option<u64>,
    pub(super) last_screen_scan_detection_content_seq: Option<u64>,
}

pub(super) fn should_skip_idle_screen_scan(input: IdleScreenScanSkipInput) -> bool {
    let stable_state = input.state == AgentState::Idle
        || (input.state == AgentState::Unknown && input.agent == Some(Agent::Codex));
    if !stable_state
        || input.agent.is_none()
        || input.pending_idle_active
        || input.agent_changed
        || input.process_exited
    {
        return false;
    }

    input.current_detection_content_seq.is_some()
        && input.last_screen_scan_detection_content_seq == input.current_detection_content_seq
}

/// Retains text, not a classification: callers still evaluate discovery and
/// lifecycle bookkeeping on every scheduled observation.
#[derive(Default)]
pub(super) struct DetectionTextCache {
    pub(super) text: String,
    revision: Option<u64>,
}

impl DetectionTextCache {
    pub(super) fn clear(&mut self) {
        self.text.clear();
        self.revision = None;
    }

    /// Returns whether the extracted text changed, not whether PTY bytes arrived.
    pub(super) fn refresh(
        &mut self,
        agent: Option<Agent>,
        content_seq: &AtomicU64,
        read: impl FnOnce() -> (String, bool),
    ) -> bool {
        let before = content_seq.load(Ordering::Acquire);
        // Identified agents retain their existing screen-read behavior everywhere.
        if agent.is_none()
            // The terminal accessor also returns empty on failure; keep retrying it.
            && !self.text.is_empty()
            && before.is_multiple_of(2)
            && self.revision == Some(before)
        {
            return false;
        }
        let (text, reusable) = read();
        let after = content_seq.load(Ordering::Acquire);
        // Writers announce themselves before touching the terminal. A read that
        // overlaps a writer must not bless either revision for future reuse.
        self.revision = (reusable && before == after && before.is_multiple_of(2)).then_some(before);
        let changed = text != self.text;
        self.text = text;
        changed
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DetectionScreenReadDecision {
    Read,
    Skip,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct DetectionScreenReadInput {
    pub(super) state: AgentState,
    pub(super) agent: Option<Agent>,
    pub(super) pending_idle_active: bool,
    pub(super) agent_changed: bool,
    pub(super) process_exited: bool,
    pub(super) current_detection_content_seq: Option<u64>,
    pub(super) last_screen_scan_detection_content_seq: Option<u64>,
}

pub(super) fn decide_detection_screen_read(
    input: DetectionScreenReadInput,
) -> DetectionScreenReadDecision {
    if should_skip_idle_screen_scan(IdleScreenScanSkipInput {
        state: input.state,
        agent: input.agent,
        pending_idle_active: input.pending_idle_active,
        agent_changed: input.agent_changed,
        process_exited: input.process_exited,
        current_detection_content_seq: input.current_detection_content_seq,
        last_screen_scan_detection_content_seq: input.last_screen_scan_detection_content_seq,
    }) {
        DetectionScreenReadDecision::Skip
    } else {
        DetectionScreenReadDecision::Read
    }
}

pub(super) fn should_publish_detection_update(
    previous: DetectionPublishState,
    next: DetectionPublishState,
    agent_changed: bool,
    process_exited: bool,
    stable_visible_signal_refresh_due: bool,
) -> bool {
    next.state != previous.state
        || next.visible_idle != previous.visible_idle
        || next.visible_blocker != previous.visible_blocker
        || next.visible_working != previous.visible_working
        || agent_changed
        || process_exited
        || (stable_visible_signal_refresh_due && next.visible_blocker && previous.visible_blocker)
}

pub(super) fn stable_visible_signal_refresh_due(
    previous: DetectionPublishState,
    next: DetectionPublishState,
    last_refresh: Option<std::time::Instant>,
    now: std::time::Instant,
) -> bool {
    let stable_visible_signal = next.visible_blocker && previous.visible_blocker;

    stable_visible_signal
        && last_refresh.is_none_or(|last_refresh| {
            now.duration_since(last_refresh) >= STABLE_VISIBLE_SIGNAL_REFRESH
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DetectionTransitionDecision {
    NoPublish,
    PublishNext,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct DetectionTransitionInput {
    pub(super) previous_publish: DetectionPublishState,
    pub(super) next_publish: DetectionPublishState,
    pub(super) agent_changed: bool,
    pub(super) process_exited: bool,
    pub(super) stable_refresh_due: bool,
    pub(super) now: std::time::Instant,
}

pub(super) fn decide_detection_transition(
    input: DetectionTransitionInput,
    pending_idle: &mut PendingIdleConfirmation,
) -> DetectionTransitionDecision {
    if pending_idle.should_hold_working_to_idle(
        input.previous_publish,
        input.next_publish,
        input.agent_changed,
        input.process_exited,
        input.now,
    ) {
        return DetectionTransitionDecision::NoPublish;
    }

    if should_publish_detection_update(
        input.previous_publish,
        input.next_publish,
        input.agent_changed,
        input.process_exited,
        input.stable_refresh_due,
    ) {
        return DetectionTransitionDecision::PublishNext;
    }

    DetectionTransitionDecision::NoPublish
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DetectionPublishDecision {
    NoPublish,
    Publish {
        state: AgentState,
        visible_idle: bool,
        visible_blocker: bool,
        visible_working: bool,
        process_exited: bool,
    },
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ScreenDetectionPublishInput {
    pub(super) current_state: AgentState,
    pub(super) last_visible_idle: bool,
    pub(super) last_visible_blocker: bool,
    pub(super) last_visible_working: bool,
    pub(super) last_visible_signal_refresh: Option<std::time::Instant>,
    pub(super) screen_detection: AgentDetection,
    pub(super) process_exited: bool,
    pub(super) agent_changed: bool,
    pub(super) now: std::time::Instant,
}

pub(super) fn decide_screen_detection_publish(
    input: ScreenDetectionPublishInput,
    pending_idle: &mut PendingIdleConfirmation,
) -> DetectionPublishDecision {
    let detection = input.screen_detection;
    let new_state = crate::terminal::state::stabilize_agent_detection(detection);
    let visible_idle = detection.visible_idle && new_state == AgentState::Idle;
    let visible_blocker = detection.visible_blocker && new_state == AgentState::Blocked;
    let visible_working = detection.visible_working && new_state == AgentState::Working;

    let previous_publish = DetectionPublishState {
        state: input.current_state,
        visible_idle: input.last_visible_idle,
        visible_blocker: input.last_visible_blocker,
        visible_working: input.last_visible_working,
    };
    let next_publish = DetectionPublishState {
        state: new_state,
        visible_idle,
        visible_blocker,
        visible_working,
    };
    let stable_refresh_due = stable_visible_signal_refresh_due(
        previous_publish,
        next_publish,
        input.last_visible_signal_refresh,
        input.now,
    );

    match decide_detection_transition(
        DetectionTransitionInput {
            previous_publish,
            next_publish,
            agent_changed: input.agent_changed,
            process_exited: input.process_exited,
            stable_refresh_due,
            now: input.now,
        },
        pending_idle,
    ) {
        DetectionTransitionDecision::NoPublish => DetectionPublishDecision::NoPublish,
        DetectionTransitionDecision::PublishNext => DetectionPublishDecision::Publish {
            state: new_state,
            visible_idle,
            visible_blocker,
            visible_working,
            process_exited: input.process_exited,
        },
    }
}

#[allow(dead_code)] // shim for tests; detection_update_for_publish_with_osc is the real path
pub(super) fn detection_update_for_publish(
    agent: Option<Agent>,
    content: &str,
    process_exited: bool,
) -> Option<crate::detect::AgentDetection> {
    detection_update_for_publish_with_osc(agent, content, "", "", process_exited)
}

pub(super) fn detection_update_for_publish_with_osc(
    agent: Option<Agent>,
    content: &str,
    osc_title: &str,
    osc_progress: &str,
    process_exited: bool,
) -> Option<crate::detect::AgentDetection> {
    if process_exited {
        return Some(crate::detect::AgentDetection {
            state: AgentState::Idle,
            skip_state_update: false,
            visible_idle: true,
            visible_blocker: false,
            visible_working: false,
        });
    }

    let detection = crate::detect::detect_agent_with_osc(agent, content, osc_title, osc_progress);
    (!detection.skip_state_update).then_some(detection)
}

pub(super) fn codex_prompt_ready(content: &str) -> bool {
    // The composer can remain visible during a turn; this is startup evidence only.
    let recent: String = content
        .lines()
        .rev()
        .take(12)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .flat_map(str::chars)
        .filter(|ch| !ch.is_whitespace())
        .collect();
    recent.contains("›AskCodextodoanything")
        && !recent.contains("model:loading")
        && !recent.contains("Resumingsession")
}

pub(super) fn observe_detection_content_change(bytes: &[u8], detection_content_seq: &AtomicU64) {
    if !bytes.is_empty() {
        detection_content_seq.fetch_add(1, Ordering::Relaxed);
    }
}

pub(super) fn mark_detection_content_changed(detection_content_seq: &AtomicU64) {
    detection_content_seq.fetch_add(1, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_question_waits_for_a_clear_screen_after_session_replacement() {
        let mut admission = PendingQuestionAdmission::default();
        let codex = QuestionOwner {
            pid: 10,
            start_token: 100,
        };

        assert!(admission.observe(1, Some(codex), true));
        assert!(!admission.observe(2, Some(codex), true));
        assert!(!admission.observe(2, Some(codex), true));
        assert!(!admission.observe(2, None, false));
        assert!(!admission.observe(2, Some(codex), true));
        assert!(!admission.observe(2, Some(codex), false));
        assert!(admission.observe(2, Some(codex), true));

        let mut late_scanner = PendingQuestionAdmission::default();
        assert!(!late_scanner.observe(2, Some(codex), true));
        assert!(!late_scanner.observe(2, Some(codex), false));
        assert!(late_scanner.observe(2, Some(codex), true));
    }

    #[test]
    fn pending_question_requires_the_owning_foreground_job() {
        let mut admission = PendingQuestionAdmission::default();
        let first = QuestionOwner {
            pid: 10,
            start_token: 100,
        };
        let replacement = QuestionOwner {
            pid: 10,
            start_token: 200,
        };

        assert!(admission.observe(1, Some(first), true));
        assert!(!admission.observe(1, None, true));
        assert!(admission.observe(1, Some(first), true));
        assert!(!admission.observe(1, Some(replacement), true));
        assert!(!admission.observe(1, Some(replacement), false));
        assert!(admission.observe(1, Some(replacement), true));
    }

    #[test]
    fn pending_question_recognizes_replacement_after_its_confirmed_clear_screen() {
        let mut scan = PendingQuestionScan::default();
        let first = QuestionOwner {
            pid: 10,
            start_token: 100,
        };
        let replacement = QuestionOwner {
            pid: 20,
            start_token: 200,
        };
        assert!(!scan.needs_foreground(false));
        assert!(scan.admission.observe(1, Some(first), true));
        assert!(!scan.admission.observe(1, Some(first), false));
        assert!(scan.needs_foreground(false));

        scan.foreground.owner = Some(first);
        scan.candidate = Some(false);
        scan.revision = Some(4);
        assert!(scan.record_foreground_owner(Some(replacement)));
        assert!(scan.candidate.is_none());
        assert!(scan.revision.is_none());
        assert!(!scan.admission.observe(1, None, false));
        assert!(!scan.admission.observe(1, Some(replacement), false));
        assert!(scan.admission.observe(1, Some(replacement), true));
    }

    #[test]
    fn pending_question_replacement_first_seen_asking_still_needs_a_clear_screen() {
        let mut admission = PendingQuestionAdmission::default();
        let first = QuestionOwner {
            pid: 10,
            start_token: 100,
        };
        let replacement = QuestionOwner {
            pid: 20,
            start_token: 200,
        };
        assert!(admission.observe(1, Some(first), true));
        assert!(!admission.observe(1, Some(first), false));
        assert!(!admission.observe(1, None, false));
        assert!(!admission.observe(1, Some(replacement), true));
        assert!(!admission.observe(2, None, false));
        assert!(!admission.observe(2, Some(replacement), true));
        assert!(!admission.observe(2, Some(replacement), false));
        assert!(admission.observe(2, Some(replacement), true));
    }

    #[test]
    fn pending_question_rechecks_clear_screen_after_detection_is_reenabled() {
        let mut scan = PendingQuestionScan::default();
        let first = QuestionOwner {
            pid: 10,
            start_token: 100,
        };
        let replacement = QuestionOwner {
            pid: 20,
            start_token: 200,
        };
        assert!(scan.admission.observe(1, Some(first), true));
        assert!(!scan.admission.observe(1, Some(first), false));

        // An epoch reset discards cached ownership but retains the last admitted owner.
        scan.foreground.clear();
        scan.candidate = Some(false);
        scan.revision = Some(7);
        assert!(scan.needs_foreground(false));
        assert!(scan.record_foreground_owner(Some(replacement)));
        assert!(scan.candidate.is_none());
        assert!(!scan.admission.observe(1, None, false));
        assert!(!scan.admission.observe(1, Some(replacement), true));
        assert!(!scan.admission.observe(1, Some(replacement), false));
        assert!(scan.admission.observe(1, Some(replacement), true));
    }

    #[test]
    fn pending_question_transition_rechecks_foreground_without_waiting_for_timer() {
        let mut scan = PendingQuestionScan::default();
        let now = Instant::now();
        scan.candidate = Some(false);
        scan.foreground.checked_at = Some(now);
        scan.record_candidate(false, 1, true);
        assert!(!scan.foreground.probe_due(now));
        scan.record_candidate(true, 2, true);
        assert!(scan.foreground.probe_due(now));
    }

    #[test]
    fn pending_question_unidentified_foreground_limits_full_discovery() {
        let mut cache = QuestionOwnerCache::default();
        let now = Instant::now();
        cache.record_probe(
            QuestionForegroundObservation::Unknown {
                group: Some(7),
                attempted_discovery: true,
            },
            now,
        );
        assert_eq!(
            cache.unidentified_group_to_skip(now + Duration::from_secs(1)),
            Some(7)
        );
        assert_eq!(
            cache.unidentified_group_to_skip(now + QUESTION_UNIDENTIFIED_RECHECK),
            None
        );
    }

    #[test]
    fn pending_question_reuses_known_foreground_owner_without_process_discovery() {
        let owner = QuestionOwner {
            pid: 10,
            start_token: 100,
        };
        let result = question_foreground_owner_with(
            1,
            Some(owner),
            None,
            |_| Some(7),
            |_, pid, start| (pid == 10 && start == 100).then_some(7),
            |_, _| panic!("unchanged owner must not trigger process discovery"),
        );
        assert!(matches!(result, QuestionForegroundObservation::Owner(found) if found == owner));

        let result = question_foreground_owner_with(
            1,
            Some(owner),
            Some(8),
            |_| Some(8),
            |_, _, _| Some(7),
            |_, _| panic!("unidentified group must be rate limited"),
        );
        assert!(matches!(
            result,
            QuestionForegroundObservation::Unknown {
                group: Some(8),
                attempted_discovery: false
            }
        ));

        let replacement = QuestionOwner {
            pid: 20,
            start_token: 200,
        };
        let result = question_foreground_owner_with(
            1,
            Some(owner),
            None,
            |_| Some(8),
            |_, pid, _| Some(if pid == owner.pid { 7 } else { 8 }),
            |_, _| Some(replacement),
        );
        assert!(
            matches!(result, QuestionForegroundObservation::Owner(found) if found == replacement)
        );

        let result = question_foreground_owner_with(
            1,
            Some(owner),
            None,
            |_| None,
            |_, _, _| panic!("missing foreground must not be guessed"),
            |_, _| panic!("missing foreground must not trigger discovery"),
        );
        assert!(matches!(
            result,
            QuestionForegroundObservation::Unknown { group: None, .. }
        ));
    }

    #[test]
    fn pending_question_foreground_checks_are_rate_limited() {
        let mut cache = QuestionOwnerCache::default();
        let now = Instant::now();
        assert!(cache.probe_due(now));
        cache.checked_at = Some(now);
        assert!(!cache.probe_due(now + Duration::from_millis(999)));
        assert!(cache.probe_due(now + Duration::from_secs(1)));
        cache.clear();
        assert!(cache.probe_due(now + Duration::from_millis(1)));
    }

    #[test]
    fn unidentified_text_cache_preserves_text_changes_and_forced_reads() {
        let sequence = AtomicU64::new(0);
        let mut cache = DetectionTextCache::default();
        assert!(cache.refresh(None, &sequence, || ("one".into(), true)));
        for _ in 0..20 {
            assert!(!cache.refresh(None, &sequence, || panic!("unchanged text was extracted")));
        }
        sequence.store(2, Ordering::Release);
        assert!(
            !cache.refresh(None, &sequence, || ("one".into(), true)),
            "bytes are not text changes"
        );
        sequence.store(4, Ordering::Release);
        assert!(cache.refresh(None, &sequence, || ("two".into(), true)));
        for _ in 0..2 {
            let mut read = false;
            assert!(!cache.refresh(Some(Agent::Codex), &sequence, || {
                read = true;
                ("two".into(), true)
            }));
            assert!(read, "identified agents must keep their existing reads");
        }
        cache.clear();
        assert!(cache.refresh(None, &sequence, || ("two".into(), true)));
        sequence.store(6, Ordering::Release);
        assert!(cache.refresh(None, &sequence, || (String::new(), false)));
        assert!(cache.refresh(None, &sequence, || ("retry after empty read".into(), true)));
    }

    #[test]
    fn unidentified_text_cache_does_not_reuse_overlapping_writes() {
        let sequence = AtomicU64::new(0);
        let mut cache = DetectionTextCache::default();
        assert!(cache.refresh(None, &sequence, || {
            sequence.store(2, Ordering::Release);
            ("old".into(), true)
        }));
        assert_eq!(
            cache.revision, None,
            "old text must not acquire the new revision"
        );
        assert!(cache.refresh(None, &sequence, || ("new".into(), true)));

        sequence.store(3, Ordering::Release);
        assert!(cache.refresh(None, &sequence, || ("during write".into(), true)));
        assert_eq!(
            cache.revision, None,
            "an in-progress write cannot be reused"
        );
        sequence.store(4, Ordering::Release);
        assert!(cache.refresh(None, &sequence, || ("completed write".into(), true)));
        assert!(!cache.refresh(None, &sequence, || panic!(
            "completed revision should be reusable"
        )));
    }

    fn publish_state(state: AgentState) -> DetectionPublishState {
        DetectionPublishState {
            state,
            visible_idle: false,
            visible_blocker: false,
            visible_working: false,
        }
    }

    fn screen_detection(state: AgentState) -> AgentDetection {
        AgentDetection {
            state,
            skip_state_update: false,
            visible_idle: state == AgentState::Idle,
            visible_blocker: false,
            visible_working: state == AgentState::Working,
        }
    }

    fn screen_publish_input(
        current_state: AgentState,
        screen_detection: AgentDetection,
        now: std::time::Instant,
    ) -> ScreenDetectionPublishInput {
        ScreenDetectionPublishInput {
            current_state,
            last_visible_idle: false,
            last_visible_blocker: false,
            last_visible_working: false,
            last_visible_signal_refresh: None,
            screen_detection,
            process_exited: false,
            agent_changed: false,
            now,
        }
    }

    fn screen_read_input(state: AgentState, current_seq: u64) -> DetectionScreenReadInput {
        DetectionScreenReadInput {
            state,
            agent: Some(Agent::Codex),
            pending_idle_active: false,
            agent_changed: false,
            process_exited: false,
            current_detection_content_seq: Some(current_seq),
            last_screen_scan_detection_content_seq: Some(10),
        }
    }

    #[test]
    fn codex_startup_prompt_survives_terminal_wraps() {
        let wrapped = "header\n› Ask Codex to do\nanything\nfooter";
        assert!(codex_prompt_ready(wrapped));
        assert!(!codex_prompt_ready(&format!("model: load\ning\n{wrapped}")));
    }

    #[test]
    fn screen_read_skips_unchanged_idle_bottom_buffer() {
        assert_eq!(
            decide_detection_screen_read(screen_read_input(AgentState::Idle, 10)),
            DetectionScreenReadDecision::Skip
        );
    }

    #[test]
    fn screen_read_skips_unchanged_ambiguous_codex_but_not_new_content_or_replacement() {
        let mut input = screen_read_input(AgentState::Unknown, 10);
        assert_eq!(
            decide_detection_screen_read(input),
            DetectionScreenReadDecision::Skip
        );
        input.current_detection_content_seq = Some(11);
        assert_eq!(
            decide_detection_screen_read(input),
            DetectionScreenReadDecision::Read
        );
        input.current_detection_content_seq = Some(10);
        input.agent_changed = true;
        assert_eq!(
            decide_detection_screen_read(input),
            DetectionScreenReadDecision::Read
        );
        input.agent_changed = false;
        input.agent = Some(Agent::Pi);
        assert_eq!(
            decide_detection_screen_read(input),
            DetectionScreenReadDecision::Read
        );
    }

    #[test]
    fn screen_read_reads_when_idle_bottom_buffer_changes() {
        assert_eq!(
            decide_detection_screen_read(screen_read_input(AgentState::Idle, 11)),
            DetectionScreenReadDecision::Read
        );
    }

    #[test]
    fn screen_read_reads_for_transitions_and_missing_agent() {
        let mut input = screen_read_input(AgentState::Idle, 10);
        input.pending_idle_active = true;
        assert_eq!(
            decide_detection_screen_read(input),
            DetectionScreenReadDecision::Read
        );

        let mut input = screen_read_input(AgentState::Idle, 10);
        input.agent_changed = true;
        assert_eq!(
            decide_detection_screen_read(input),
            DetectionScreenReadDecision::Read
        );

        let mut input = screen_read_input(AgentState::Idle, 10);
        input.process_exited = true;
        assert_eq!(
            decide_detection_screen_read(input),
            DetectionScreenReadDecision::Read
        );

        let mut input = screen_read_input(AgentState::Idle, 10);
        input.agent = None;
        assert_eq!(
            decide_detection_screen_read(input),
            DetectionScreenReadDecision::Read
        );
    }

    #[test]
    fn pending_idle_holds_working_to_plain_idle_until_confirmed() {
        let now = std::time::Instant::now();
        let previous = publish_state(AgentState::Working);
        let next = publish_state(AgentState::Idle);
        let mut pending = PendingIdleConfirmation::default();

        assert!(pending.should_hold_working_to_idle(previous, next, false, false, now));
        assert!(pending.should_hold_working_to_idle(
            previous,
            next,
            false,
            false,
            now + AGENT_PENDING_IDLE_RECHECK
        ));
        assert!(pending.should_hold_working_to_idle(
            previous,
            next,
            false,
            false,
            now + AGENT_PENDING_IDLE_RECHECK * 2
        ));
        assert!(!pending.should_hold_working_to_idle(
            previous,
            next,
            false,
            false,
            now + AGENT_PENDING_IDLE_RECHECK * 3
        ));
    }

    #[test]
    fn visible_idle_bypasses_plain_idle_hold() {
        let now = std::time::Instant::now();
        let previous = publish_state(AgentState::Working);
        let mut next = publish_state(AgentState::Idle);
        next.visible_idle = true;
        let mut pending = PendingIdleConfirmation::default();

        assert!(!pending.should_hold_working_to_idle(previous, next, false, false, now));
    }

    #[test]
    fn transition_decision_publishes_next_for_visible_blocker() {
        let now = std::time::Instant::now();
        let mut pending_idle = PendingIdleConfirmation::default();
        let mut blocked = publish_state(AgentState::Blocked);
        blocked.visible_blocker = true;

        assert_eq!(
            decide_detection_transition(
                DetectionTransitionInput {
                    previous_publish: publish_state(AgentState::Idle),
                    next_publish: blocked,
                    agent_changed: false,
                    process_exited: false,
                    stable_refresh_due: false,
                    now,
                },
                &mut pending_idle,
            ),
            DetectionTransitionDecision::PublishNext
        );
    }

    #[test]
    fn screen_publish_keeps_visible_working_without_pty_activity() {
        let now = std::time::Instant::now();
        let mut pending_idle = PendingIdleConfirmation::default();

        assert_eq!(
            decide_screen_detection_publish(
                screen_publish_input(AgentState::Idle, screen_detection(AgentState::Working), now,),
                &mut pending_idle,
            ),
            DetectionPublishDecision::Publish {
                state: AgentState::Working,
                visible_idle: false,
                visible_blocker: false,
                visible_working: true,
                process_exited: false,
            }
        );
    }

    #[test]
    fn screen_publish_can_publish_idle_without_input_taint_delay() {
        let now = std::time::Instant::now();
        let mut pending_idle = PendingIdleConfirmation::default();

        assert_eq!(
            decide_screen_detection_publish(
                screen_publish_input(AgentState::Blocked, screen_detection(AgentState::Idle), now,),
                &mut pending_idle,
            ),
            DetectionPublishDecision::Publish {
                state: AgentState::Idle,
                visible_idle: true,
                visible_blocker: false,
                visible_working: false,
                process_exited: false,
            }
        );
    }

    #[test]
    fn detection_content_change_tracks_raw_nonempty_reads_for_scan_scheduling() {
        let seq = AtomicU64::new(0);

        observe_detection_content_change(b"", &seq);
        assert_eq!(seq.load(Ordering::Relaxed), 0);

        observe_detection_content_change(b"\x1b[?2026h", &seq);
        assert_eq!(seq.load(Ordering::Relaxed), 1);

        observe_detection_content_change(b"body bytes", &seq);
        assert_eq!(seq.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn local_terminal_mutations_can_invalidate_idle_scan_skip() {
        let seq = AtomicU64::new(0);

        mark_detection_content_changed(&seq);

        assert_eq!(seq.load(Ordering::Relaxed), 1);
    }
}
