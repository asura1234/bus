use crate::agents;
use crate::agents::AgentKind;
use crate::agents::AgentState;
use crate::terminal::emulator::PaneTerminal;
use crate::terminal::events::TerminalEvent;
use crate::terminal::runtime::detection_policy::apply_driver_controls;
use crate::terminal::runtime::detection_policy::decide_detection_screen_read;
use crate::terminal::runtime::detection_policy::decide_screen_detection_publish;
use crate::terminal::runtime::detection_policy::detection_update_for_publish_with_osc;
use crate::terminal::runtime::detection_policy::DetectionPublishDecision;
use crate::terminal::runtime::detection_policy::DetectionScreenReadDecision;
use crate::terminal::runtime::detection_policy::DetectionScreenReadInput;
use crate::terminal::runtime::detection_policy::PendingIdleConfirmation;
use crate::terminal::runtime::detection_policy::ScreenDetectionPublishInput;
use crate::terminal::runtime::detection_policy::AGENT_STARTUP_GRACE_WINDOW;
use crate::terminal::runtime::detection_process::apply_foreground_shell_agent_action;
use crate::terminal::runtime::detection_process::clear_osc_evidence_for_agent_transition;
use crate::terminal::runtime::detection_process::foreground_group_changed;
use crate::terminal::runtime::detection_process::foreground_shell_agent_action;
use crate::terminal::runtime::detection_process::probe_foreground_process;
use crate::terminal::runtime::detection_process::process_group_for_change_tracking;
use crate::terminal::runtime::detection_process::process_is_alive;
#[cfg(windows)]
use crate::terminal::runtime::detection_process::should_observe_foreground_process_group;
use crate::terminal::runtime::detection_process::should_probe_foreground_job;
use crate::terminal::runtime::detection_process::sync_content_change_acquisition;
use crate::terminal::runtime::detection_process::track_agent_leader;
use crate::terminal::runtime::detection_process::AgentDetectionPresence;
use crate::terminal::runtime::detection_process::ForegroundShellAgentAction;
use crate::terminal::runtime::detection_process::ProcessProbeInput;
use crate::terminal::runtime::AgentDetection;
use crate::utils::ids::PaneId;
use crate::utils::render::signal::RenderSignal;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::sync::atomic::{AtomicBool, AtomicU32};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio::sync::Notify;
use tracing::info;
use tracing::warn;

pub(super) async fn publish_state_changed_event(
    state_events: mpsc::Sender<TerminalEvent>,
    pane_id: PaneId,
    agent: Option<AgentKind>,
    state: AgentState,
    visible_blocker: bool,
    process_exited: bool,
    exited_process: Option<crate::platform::ProcessInstance>,
    observed_at: std::time::Instant,
) {
    // This runs on the async detector task, not the PTY reader thread.
    // Waiting for queue space here preserves correctness-critical state transitions
    // without blocking pane I/O.
    if let Err(e) = state_events
        .send(TerminalEvent::StateChanged {
            pane_id,
            agent,
            state,
            visible_blocker,
            process_exited,
            exited_process,
            observed_at,
        })
        .await
    {
        warn!(
            pane = pane_id.raw(),
            err = %e,
            "failed to deliver StateChanged event"
        );
    }
}

pub(super) async fn publish_agent_process_detected_event(
    state_events: mpsc::Sender<TerminalEvent>,
    pane_id: PaneId,
    agent: AgentKind,
    replaced: Option<crate::platform::ProcessInstance>,
    observed_at: std::time::Instant,
) {
    if let Err(e) = state_events
        .send(TerminalEvent::AgentProcessDetected {
            pane_id,
            agent,
            replaced,
            observed_at,
        })
        .await
    {
        warn!(
            pane = pane_id.raw(),
            err = %e,
            "failed to deliver AgentProcessDetected event"
        );
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct AgentDetectionPublishUpdate {
    pub(super) state: AgentState,
    pub(super) visible_idle: bool,
    pub(super) visible_blocker: bool,
    pub(super) visible_working: bool,
    pub(super) process_exited: bool,
    /// With `process_exited`, the exited agent job leader once that process is gone.
    pub(super) exited_process: Option<crate::platform::ProcessInstance>,
}

pub(super) async fn apply_agent_detection_publish_update(
    state_events: mpsc::Sender<TerminalEvent>,
    pane_id: PaneId,
    agent: Option<AgentKind>,
    update: AgentDetectionPublishUpdate,
    observed_at: std::time::Instant,
    state: &mut AgentState,
    last_visible_idle: &mut bool,
    last_visible_blocker: &mut bool,
    last_visible_working: &mut bool,
    last_visible_signal_refresh: &mut Option<std::time::Instant>,
    foreground_shell_exit_reported: &mut bool,
) {
    *state = update.state;
    *last_visible_idle = update.visible_idle;
    *last_visible_blocker = update.visible_blocker;
    *last_visible_working = update.visible_working;
    *last_visible_signal_refresh = if update.visible_blocker || update.visible_working {
        Some(observed_at)
    } else {
        None
    };
    if update.process_exited {
        *foreground_shell_exit_reported = true;
    }
    publish_state_changed_event(
        state_events,
        pane_id,
        agent,
        update.state,
        update.visible_blocker,
        update.process_exited,
        update.exited_process,
        observed_at,
    )
    .await;
}

pub(super) fn spawn_detection_task(
    pane_id: PaneId,
    agent_detection: AgentDetection,
    initial_agent: Option<AgentKind>,
    child_pid: Arc<AtomicU32>,
    terminal: Arc<PaneTerminal>,
    events: mpsc::Sender<TerminalEvent>,
    detection_content_seq: Arc<AtomicU64>,
    screen_detection: Arc<super::screen_detection::ScreenDetectionCache>,
    render_notify: Arc<Notify>,
    render_dirty: Arc<RenderSignal>,
    kimi_code_home: Arc<Mutex<Option<PathBuf>>>,
) -> (
    Arc<AtomicBool>,
    Arc<Mutex<super::detection_context::DetectionContext>>,
    Option<tokio::task::AbortHandle>,
) {
    let managed_launch_pending = Arc::new(AtomicBool::new(false));
    let detection_context = Arc::new(Mutex::new(
        super::detection_context::DetectionContext::default(),
    ));
    if agent_detection != AgentDetection::Enabled {
        return (managed_launch_pending, detection_context, None);
    }
    let task = DetectionTask {
        pane_id,
        child_pid,
        terminal,
        state_events: events,
        detection_content_seq,
        managed_launch_pending: managed_launch_pending.clone(),
        render_notify,
        render_dirty,
        kimi_code_home,
        detection_context: detection_context.clone(),
        screen_detection,
    };
    let handle = tokio::spawn(task.run(initial_agent));
    (
        managed_launch_pending,
        detection_context,
        Some(handle.abort_handle()),
    )
}

struct DetectionTask {
    pane_id: PaneId,
    child_pid: Arc<AtomicU32>,
    terminal: Arc<PaneTerminal>,
    state_events: mpsc::Sender<TerminalEvent>,
    detection_content_seq: Arc<AtomicU64>,
    screen_detection: Arc<super::screen_detection::ScreenDetectionCache>,
    managed_launch_pending: Arc<AtomicBool>,
    detection_context: Arc<Mutex<super::detection_context::DetectionContext>>,
    render_notify: Arc<Notify>,
    render_dirty: Arc<RenderSignal>,
    /// Current managed Kimi home, rebound by native launches into this pane.
    kimi_code_home: Arc<Mutex<Option<PathBuf>>>,
}

struct DetectionState {
    agent_presence: AgentDetectionPresence,
    state: AgentState,
    last_visible_idle: bool,
    last_process_check: Instant,
    #[cfg(windows)]
    last_observation: (Instant, Option<u64>),
    last_foreground_pgid: Option<u32>,
    has_process_probe: bool,
    acquisition_started_at: Option<Instant>,
    last_content_change_at: Option<Instant>,
    last_pty_activity_at: Option<Instant>,
    pending_foreground_shell_clear: bool,
    foreground_shell_exit_reported: bool,
    pending_restore_probe: bool,
    last_visible_blocker: bool,
    last_visible_working: bool,
    last_visible_signal_refresh: Option<Instant>,
    last_detection_text: String,
    last_screen_scan_detection_content_seq: Option<u64>,
    agent_startup_grace_until: Option<Instant>,
    managed_launch_pending_seen: bool,
    /// The identified agent job's leader process, kept until its exit is published.
    agent_leader: Option<crate::platform::ProcessInstance>,
    pending_idle: PendingIdleConfirmation,
    kimi_turn_cache: crate::agents::providers::kimi::wire::MainTurnCache,
}

impl DetectionState {
    fn new(initial_agent: Option<AgentKind>) -> Self {
        Self {
            agent_presence: AgentDetectionPresence::from_agent(initial_agent),
            state: AgentState::Idle,
            last_visible_idle: initial_agent.is_some(),
            last_process_check: Instant::now(),
            #[cfg(windows)]
            last_observation: (Instant::now(), Some(0)),
            last_foreground_pgid: None,
            has_process_probe: false,
            acquisition_started_at: None,
            last_content_change_at: None,
            last_pty_activity_at: None,
            pending_foreground_shell_clear: false,
            foreground_shell_exit_reported: false,
            pending_restore_probe: initial_agent.is_some(),
            last_visible_blocker: false,
            last_visible_working: false,
            last_visible_signal_refresh: None,
            last_detection_text: String::new(),
            last_screen_scan_detection_content_seq: None,
            agent_startup_grace_until: None,
            managed_launch_pending_seen: false,
            agent_leader: None,
            pending_idle: PendingIdleConfirmation::default(),
            kimi_turn_cache: crate::agents::providers::kimi::wire::MainTurnCache::default(),
        }
    }
}

impl DetectionTask {
    async fn run(self, initial_agent: Option<AgentKind>) {
        let mut status = DetectionState::new(initial_agent);
        tokio::time::sleep(Duration::from_millis(50)).await;
        loop {
            let mut agent = status.agent_presence.current_agent();
            self.screen_detection
                .wait_until(&self.terminal, agent, self.tick_delay(&status))
                .await;
            let now = Instant::now();
            let pid = self.child_pid.load(Ordering::Acquire);
            let (foreground_pgid, process_group_changed, should_check_process) =
                self.observe_foreground_group(&mut status, pid, now);
            let mut agent_changed = false;
            if should_check_process {
                agent_changed = self
                    .check_process(
                        &mut status,
                        pid,
                        foreground_pgid,
                        process_group_changed,
                        now,
                    )
                    .await;
                if agent_changed {
                    agent = status.agent_presence.current_agent();
                }
            }
            let pid = self.child_pid.load(Ordering::Acquire);
            // Keep the terminal restore side effect separate from render notification state.
            #[allow(clippy::collapsible_if)]
            if pid > 0
                && self
                    .terminal
                    .maybe_restore_host_terminal_theme(self.pane_id, pid, || {
                        super::detection_process::foreground_job(pid)
                    })
            {
                if self.render_dirty.request_pty(self.pane_id) {
                    self.render_notify.notify_one();
                }
            }
            let process_exited = status.pending_foreground_shell_clear
                && agent.is_some()
                && !status.foreground_shell_exit_reported;
            let launch_pending = self.managed_launch_pending.load(Ordering::Acquire);
            if launch_pending && !status.managed_launch_pending_seen {
                status.agent_startup_grace_until = Some(now + AGENT_STARTUP_GRACE_WINDOW);
            }
            status.managed_launch_pending_seen = launch_pending;
            if self.startup_grace_blocks_read(&mut status, now, process_exited) {
                continue;
            }
            self.scan_screen(
                &mut status,
                agent,
                agent_changed,
                process_group_changed,
                process_exited,
                now,
            )
            .await;
        }
    }

    fn tick_delay(&self, status: &DetectionState) -> Duration {
        super::detection_policy::detection_tick_delay(
            self.terminal.has_transient_default_color_override(),
            status.pending_idle.active(),
            status.agent_presence.current_agent().is_some(),
        )
    }

    fn observe_foreground_group(
        &self,
        status: &mut DetectionState,
        pid: u32,
        now: Instant,
    ) -> (Option<u32>, bool, bool) {
        let agent = status.agent_presence.current_agent();
        let process_probe_input = ProcessProbeInput {
            current_agent: agent,
            foreground_pgid: status.last_foreground_pgid,
            last_foreground_pgid: status.last_foreground_pgid,
            has_process_probe: status.has_process_probe,
            acquisition_age: status
                .acquisition_started_at
                .map(|started| now.duration_since(started)),
            pending_foreground_shell_clear: status.pending_foreground_shell_clear,
            pending_restore_probe: status.pending_restore_probe,
            elapsed_since_process_check: now.duration_since(status.last_process_check),
        };
        #[cfg(windows)]
        let content_seq = self.detection_content_seq.load(Ordering::Relaxed);
        #[cfg(windows)]
        let last_content_seq = status.last_observation.1;
        #[cfg(windows)]
        let foreground_observation_due = should_observe_foreground_process_group(
            last_content_seq != Some(content_seq)
                && (last_content_seq.is_some()
                    || now.duration_since(status.last_observation.0)
                        >= super::detection_policy::TICK_IDENTIFIED),
            process_probe_input,
        );
        #[cfg(not(windows))]
        let foreground_observation_due = true;
        let foreground_pgid = match (pid, foreground_observation_due) {
            (0, _) => None,
            (_, true) => agents::foreground_process_group_id(pid),
            _ => status.last_foreground_pgid,
        };
        #[cfg(windows)]
        if pid > 0 && foreground_observation_due {
            let retry = last_content_seq.is_some() && last_content_seq != Some(content_seq);
            status.last_observation = (now, (!retry).then_some(content_seq));
        }
        let process_group_changed =
            foreground_group_changed(foreground_pgid, status.last_foreground_pgid);
        let should_check_process = pid > 0 && {
            let process_probe_input = ProcessProbeInput {
                foreground_pgid,
                ..process_probe_input
            };
            should_probe_foreground_job(process_probe_input)
        };

        (foreground_pgid, process_group_changed, should_check_process)
    }

    async fn check_process(
        &self,
        status: &mut DetectionState,
        pid: u32,
        foreground_pgid: Option<u32>,
        process_group_changed: bool,
        now: Instant,
    ) -> bool {
        status.last_process_check = now;
        let had_process_probe = status.has_process_probe;
        status.has_process_probe = true;
        let probe = probe_foreground_process(pid, foreground_pgid);
        let process_name = probe.process_name;
        let process_group_id = probe.process_group_id;
        let tracked_process_group_id =
            process_group_for_change_tracking(foreground_pgid, process_group_id);
        let foreground_is_pane_shell = probe.foreground_is_pane_shell;
        let new_agent = probe.agent;

        let previous_agent = status.agent_presence.current_agent();
        let foreground_action = foreground_shell_agent_action(
            previous_agent,
            new_agent,
            foreground_is_pane_shell,
            status.foreground_shell_exit_reported,
        );
        let changed = apply_foreground_shell_agent_action(
            &mut status.agent_presence,
            foreground_action,
            previous_agent,
            new_agent,
            &mut status.pending_foreground_shell_clear,
            &mut status.foreground_shell_exit_reported,
        );
        status.last_foreground_pgid = tracked_process_group_id;
        if new_agent.is_some() {
            status.acquisition_started_at = None;
            status.last_content_change_at = None;
        } else if status.agent_presence.current_agent().is_none()
            && had_process_probe
            && process_group_changed
        {
            status.acquisition_started_at = Some(now);
        }
        status.pending_restore_probe = false;

        let replaced = track_agent_leader(
            &mut status.agent_leader,
            new_agent,
            status.agent_presence.current_agent().is_some(),
            process_group_id,
        );
        // A new leader under the same agent kind is a restart the shell never saw.
        let restarted = replaced.is_some() && !changed && previous_agent == new_agent;
        if changed || restarted {
            self.accept_agent_transition(
                status,
                previous_agent,
                if restarted {
                    ForegroundShellAgentAction::ReportReplacementProcess
                } else {
                    foreground_action
                },
                process_name,
                process_group_id,
                replaced,
                now,
            )
            .await;
        }
        changed || restarted
    }

    async fn accept_agent_transition(
        &self,
        status: &mut DetectionState,
        previous_agent: Option<AgentKind>,
        foreground_action: ForegroundShellAgentAction,
        process_name: Option<String>,
        process_group_id: Option<u32>,
        replaced: Option<crate::platform::ProcessInstance>,
        now: Instant,
    ) {
        let agent = status.agent_presence.current_agent();
        if agent != previous_agent
            || foreground_action == ForegroundShellAgentAction::ReportReplacementProcess
        {
            status.pending_idle.clear();
            status.last_screen_scan_detection_content_seq = None;
            // A replacement agent must not inherit OSC
            // evidence from the previous process; a first
            // acquisition keeps the evidence its own
            // process already emitted.
            clear_osc_evidence_for_agent_transition(&self.terminal, previous_agent);
            if let Some(agent) = agent {
                status.agent_startup_grace_until = Some(now + AGENT_STARTUP_GRACE_WINDOW);
                status.state = AgentState::Unknown;
                status.last_visible_idle = false;
                status.last_visible_blocker = false;
                status.last_visible_working = false;
                status.last_visible_signal_refresh = None;
                publish_agent_process_detected_event(
                    self.state_events.clone(),
                    self.pane_id,
                    agent,
                    replaced,
                    now,
                )
                .await;
            } else {
                status.agent_startup_grace_until = None;
            }
        }
        if let Some(process_name) = process_name {
            info!(
                pane = self.pane_id.raw(),
                previous_agent = ?previous_agent,
                ?agent,
                process = %process_name,
                pgid = ?process_group_id,
                "agent changed"
            );
        } else {
            info!(
                pane = self.pane_id.raw(),
                previous_agent = ?previous_agent,
                ?agent,
                pgid = ?process_group_id,
                "agent changed"
            );
        }
    }

    fn startup_grace_blocks_read(
        &self,
        status: &mut DetectionState,
        now: Instant,
        process_exited: bool,
    ) -> bool {
        if let Some(until) = status.agent_startup_grace_until {
            if process_exited {
                status.agent_startup_grace_until = None;
                status.last_screen_scan_detection_content_seq = None;
                status.pending_idle.clear();
            } else {
                self.screen_detection
                    .observe_if_stale(&self.terminal, status.agent_presence.current_agent());
                if now < until {
                    status.pending_idle.clear();
                    return true;
                }
                status.agent_startup_grace_until = None;
                status.pending_idle.clear();
                return true;
            }
        }

        false
    }

    async fn scan_screen(
        &self,
        status: &mut DetectionState,
        agent: Option<AgentKind>,
        agent_changed: bool,
        process_group_changed: bool,
        process_exited: bool,
        now: Instant,
    ) {
        let managed_launch_pending = self.managed_launch_pending.load(Ordering::Acquire);
        let has_obligation = managed_launch_pending
            || agent.is_some()
                && self
                    .detection_context
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .obligation;
        let current_detection_content_seq = if agent.is_some() {
            Some(self.detection_content_seq.load(Ordering::Relaxed))
        } else {
            None
        };
        match decide_detection_screen_read(DetectionScreenReadInput {
            state: status.state,
            agent,
            pending_idle_active: status.pending_idle.active()
                || has_obligation
                || self.screen_detection.needs_refresh(agent),
            agent_changed,
            process_exited,
            current_detection_content_seq,
            last_screen_scan_detection_content_seq: status.last_screen_scan_detection_content_seq,
        }) {
            DetectionScreenReadDecision::Read => {}
            DetectionScreenReadDecision::Skip => return,
        }

        let content = self
            .screen_detection
            .observe(&self.terminal, agent, process_exited);
        let pty_activity = current_detection_content_seq
            .is_some_and(|seq| seq != status.last_screen_scan_detection_content_seq.unwrap_or(0));
        status.last_screen_scan_detection_content_seq = current_detection_content_seq;
        let content_changed = content != status.last_detection_text;
        status.last_detection_text.clone_from(&content);
        if pty_activity && status.state == AgentState::Working {
            status.last_pty_activity_at = Some(now);
        }
        // A confirmed process exit is not a screen inference, so a retained
        // viewer must not hold it back.
        if !process_exited && agents::should_skip_state_update(agent, &content) {
            status.pending_idle.clear();
            return;
        }
        sync_content_change_acquisition(
            status.agent_presence.current_agent(),
            process_group_changed,
            content_changed,
            now,
            &mut status.acquisition_started_at,
            &mut status.last_content_change_at,
        );

        let osc_title = self.terminal.agent_osc_title();
        let osc_progress = self.terminal.agent_osc_progress();
        let Some(mut screen_detection) = detection_update_for_publish_with_osc(
            agent,
            &content,
            &osc_title,
            &osc_progress,
            process_exited,
            managed_launch_pending,
        ) else {
            status.pending_idle.clear();
            return;
        };
        screen_detection = apply_driver_controls(&content, screen_detection, process_exited);
        if agent == Some(AgentKind::Kimi) && !process_exited {
            let Some(adjusted) = self.kimi_command_screen(status, &content, screen_detection)
            else {
                return;
            };
            screen_detection = adjusted;
        }
        if !process_exited {
            let grok_scrollback = agent == Some(AgentKind::Grok)
                && crate::agents::grok_surface::scrollback_has_composer(&content);
            screen_detection = self.obligation_detection(
                status,
                agent,
                screen_detection,
                has_obligation,
                grok_scrollback,
                now,
            );
        }
        let decision = decide_screen_detection_publish(
            ScreenDetectionPublishInput {
                screen_detection,
                current_state: status.state,
                last_visible_idle: status.last_visible_idle,
                last_visible_blocker: status.last_visible_blocker,
                last_visible_working: status.last_visible_working,
                last_visible_signal_refresh: status.last_visible_signal_refresh,
                process_exited,
                agent_changed,
                now,
            },
            &mut status.pending_idle,
        );
        self.publish_screen_detection(status, agent, decision, now)
            .await;
    }

    fn obligation_detection(
        &self,
        status: &DetectionState,
        agent: Option<AgentKind>,
        screen_detection: crate::agents::AgentDetection,
        has_obligation: bool,
        grok_scrollback: bool,
        now: Instant,
    ) -> crate::agents::AgentDetection {
        let screen = self.terminal.active_ansi();
        let cursor = self
            .terminal
            .cursor_state()
            .map(|cursor| (cursor.x, cursor.y));
        let context = self
            .detection_context
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let ready = grok_scrollback
            || context
                .ready(agent, &screen, cursor)
                .unwrap_or(screen_detection.visible_idle);
        let pty_working = status.state == AgentState::Working
            && status.last_pty_activity_at.is_some_and(|at| {
                now.saturating_duration_since(at) < super::detection_policy::AGENT_PENDING_IDLE_CAP
            });
        super::detection_policy::apply_obligation_detection(
            screen_detection,
            has_obligation,
            ready,
            context.working(now) || pty_working,
        )
    }

    fn kimi_command_screen(
        &self,
        status: &mut DetectionState,
        content: &str,
        screen_detection: crate::agents::AgentDetection,
    ) -> Option<crate::agents::AgentDetection> {
        let home = self
            .kimi_code_home
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let adjusted = classify_kimi_command_screen(
            &self.terminal,
            home.as_deref(),
            &mut status.kimi_turn_cache,
            content,
            screen_detection,
        );
        if adjusted.is_none() {
            status.pending_idle.clear();
        }
        adjusted
    }

    async fn publish_screen_detection(
        &self,
        status: &mut DetectionState,
        agent: Option<AgentKind>,
        decision: DetectionPublishDecision,
        now: Instant,
    ) {
        match decision {
            DetectionPublishDecision::NoPublish => {}
            DetectionPublishDecision::Publish {
                state: new_state,
                visible_idle,
                visible_blocker,
                visible_working,
                process_exited: publish_process_exited,
            } => {
                // The exited job leader is named only once it is gone: a suspended
                // agent can come back and must keep reporting its session.
                let exited_process = publish_process_exited
                    .then(|| status.agent_leader.take())
                    .flatten()
                    .filter(|leader| !process_is_alive(*leader));
                apply_agent_detection_publish_update(
                    self.state_events.clone(),
                    self.pane_id,
                    agent,
                    AgentDetectionPublishUpdate {
                        state: new_state,
                        visible_idle,
                        visible_blocker,
                        visible_working,
                        process_exited: publish_process_exited,
                        exited_process,
                    },
                    now,
                    &mut status.state,
                    &mut status.last_visible_idle,
                    &mut status.last_visible_blocker,
                    &mut status.last_visible_working,
                    &mut status.last_visible_signal_refresh,
                    &mut status.foreground_shell_exit_reported,
                )
                .await;
            }
        }
    }
}

/// Resolve the command marker against native wire evidence, or its strict
/// styled-header fallback. `None` means the remaining screen is a viewer.
pub(super) fn classify_kimi_command_screen(
    terminal: &PaneTerminal,
    home: Option<&std::path::Path>,
    cache: &mut crate::agents::providers::kimi::wire::MainTurnCache,
    content: &str,
    screen_detection: crate::agents::AgentDetection,
) -> Option<crate::agents::AgentDetection> {
    if !crate::agents::manifest::kimi_running_command_is_winner(content) {
        return Some(screen_detection);
    }
    let turn = crate::agents::providers::kimi::activity::refresh_running_command_turn(home, cache);
    let has_command_suffix =
        crate::agents::providers::kimi::activity::running_command_has_command_suffix(content);
    let ansi = turn.is_none().then(|| terminal.visible_ansi());
    let line_is_bold = ansi
        .as_deref()
        .and_then(crate::agents::providers::kimi::activity::running_command_line_is_bold);
    if crate::agents::providers::kimi::activity::running_command_text_is_live(
        turn,
        line_is_bold,
        has_command_suffix,
    ) {
        return Some(screen_detection);
    }
    let adjusted = crate::agents::manifest::kimi_screen_without_running_command(content);
    (!adjusted.skip_state_update).then_some(adjusted)
}

#[cfg(test)]
mod blocked_tests {
    use super::*;

    // The update chooser has no provider-specific dialog parser. Resume/Quit
    // represents the same generic stop with no safe automatic submission.
    const UPDATE: &str = "New version available: 2.4.1\n❯ Install update now\n  Continue with current version\n↑/↓ to select, Enter to confirm";

    #[tokio::test]
    async fn startup_grace_publishes_screen_facts_without_advancing_lifecycle() {
        let (runtime, mut writes) = super::super::TerminalRuntime::test_with_channel(100, 30);
        runtime.test_process_pty_bytes(b"Context compacted: 209.9k -> 37.8k tokens (131.2s)\r\n");
        let (events, mut received) = mpsc::channel(16);
        let task = DetectionTask {
            pane_id: runtime.pane_id,
            child_pid: runtime.child_pid.clone(),
            terminal: runtime.terminal.clone(),
            state_events: events,
            detection_content_seq: runtime.detection_content_seq.clone(),
            managed_launch_pending: runtime.managed_launch_pending.clone(),
            detection_context: runtime.detection_context.clone(),
            screen_detection: runtime.screen_detection.clone(),
            render_notify: Arc::new(Notify::new()),
            render_dirty: Arc::new(RenderSignal::new()),
            kimi_code_home: Arc::new(Mutex::new(None)),
        };
        let now = Instant::now();
        let mut status = DetectionState::new(Some(AgentKind::Grok));
        status.state = AgentState::Unknown;
        status.agent_startup_grace_until = Some(now + AGENT_STARTUP_GRACE_WINDOW);
        assert!(task.startup_grace_blocks_read(&mut status, now, false));
        let facts = runtime
            .cached_screen_detection(Some(AgentKind::Grok))
            .expect("startup grace must not hide a live compaction banner");
        assert!(facts.compaction_banner);
        assert_eq!(status.state, AgentState::Unknown);
        assert!(received.try_recv().is_err());
        assert!(writes.try_recv().is_err());
        runtime.test_process_pty_bytes(b"\x1b[?2026hpartial redraw");
        assert!(task.startup_grace_blocks_read(&mut status, now, false));
        assert!(runtime
            .cached_screen_detection(Some(AgentKind::Grok))
            .is_none());
    }

    async fn scan_with_obligation(
        screen: &str,
        startup: bool,
        obligation: bool,
    ) -> (AgentState, bool) {
        let (runtime, mut writes) = super::super::TerminalRuntime::test_with_channel(100, 30);
        runtime.test_process_pty_bytes(screen.replace('\n', "\r\n").as_bytes());
        runtime.set_detection_context(
            AgentKind::Kimi,
            obligation,
            None,
            Some(Box::new(|_: &str| {
                super::super::InputObservation::Unavailable
            })),
        );
        runtime
            .managed_launch_pending
            .store(startup, Ordering::Release);
        let result = runtime
            .test_scan_detection_context(AgentKind::Kimi, AgentState::Unknown)
            .await;
        assert!(writes.try_recv().is_err());
        result
    }

    impl super::super::TerminalRuntime {
        pub(crate) async fn test_scan_detection_context(
            &self,
            kind: AgentKind,
            previous: AgentState,
        ) -> (AgentState, bool) {
            self.test_scan_detection_context_for_agent(Some(kind), previous)
                .await
        }

        async fn test_scan_detection_context_for_agent(
            &self,
            kind: Option<AgentKind>,
            previous: AgentState,
        ) -> (AgentState, bool) {
            let (state, event) = self.test_scan_detection_event(kind, previous).await;
            let published_blocked = matches!(
                event,
                Some(TerminalEvent::StateChanged {
                    state: AgentState::Blocked,
                    ..
                })
            );
            (state, published_blocked)
        }

        pub(crate) async fn test_scan_detection_event(
            &self,
            kind: Option<AgentKind>,
            previous: AgentState,
        ) -> (AgentState, Option<TerminalEvent>) {
            self.screen_detection.prepare_test_tick();
            let (events, mut received) = mpsc::channel(16);
            let task = DetectionTask {
                pane_id: self.pane_id,
                child_pid: self.child_pid.clone(),
                terminal: self.terminal.clone(),
                state_events: events,
                detection_content_seq: self.detection_content_seq.clone(),
                managed_launch_pending: self.managed_launch_pending.clone(),
                detection_context: self.detection_context.clone(),
                screen_detection: self.screen_detection.clone(),
                render_notify: Arc::new(Notify::new()),
                render_dirty: Arc::new(RenderSignal::default()),
                kimi_code_home: Arc::new(Mutex::new(None)),
            };
            let mut status = DetectionState::new(kind);
            status.state = previous;
            status.last_visible_idle = false;
            task.scan_screen(&mut status, kind, false, false, false, Instant::now())
                .await;
            (status.state, received.try_recv().ok())
        }
    }

    async fn scan(screen: &str, startup: bool) -> (AgentState, bool) {
        scan_with_obligation(screen, startup, false).await
    }

    #[tokio::test]
    async fn unknown_startup_update_is_published_blocked_before_timeout() {
        assert_eq!(scan(UPDATE, true).await, (AgentState::Blocked, true));
        assert_eq!(
            scan("Resume\nQuit", true).await,
            (AgentState::Blocked, true)
        );
    }

    #[tokio::test]
    async fn visible_generic_controls_block_without_a_request() {
        assert_eq!(scan(UPDATE, false).await, (AgentState::Blocked, true));
    }

    #[tokio::test]
    async fn current_request_generic_dialog_is_published_blocked() {
        assert_eq!(
            scan_with_obligation(UPDATE, false, true).await,
            (AgentState::Blocked, true)
        );
    }

    #[tokio::test]
    async fn visible_kimi_work_wins_over_generic_blocked_fallback() {
        assert_eq!(
            scan("kimi-k2.5 thinking [2 agents running]", true).await,
            (AgentState::Working, false)
        );
    }

    async fn scan_codex_controls(screen: &str) -> (AgentState, bool) {
        let (runtime, mut writes) = super::super::TerminalRuntime::test_with_channel(180, 64);
        runtime.test_process_pty_bytes(screen.replace('\n', "\r\n").as_bytes());
        let result = runtime
            .test_scan_detection_context(AgentKind::Codex, AgentState::Working)
            .await;
        assert!(
            writes.try_recv().is_err(),
            "state detection never answers controls"
        );
        result
    }

    #[tokio::test]
    async fn driver_pending_question_shortcut_does_not_replace_live_working_state() {
        for screen in [
            include_str!("../../../tests/fixtures/codex-question/collapsed.txt"),
            include_str!("../../../tests/fixtures/codex-question/collapsed-warning.txt"),
            include_str!(
                "../../../tests/fixtures/codex-question/queued-message-hides-question.txt"
            ),
        ] {
            assert_eq!(
                scan_codex_controls(screen).await,
                (AgentState::Working, false),
                "{screen}"
            );
        }
    }

    #[tokio::test]
    async fn driver_foreground_controls_override_working_and_pending_question_chrome() {
        for screen in [
            include_str!("../../../tests/fixtures/codex-question/expanded-working.txt"),
            "• Working (4s • esc to interrupt)\n• Queued follow-up inputs\n  ? 1 question\n    shift+left to answer\nPress enter to confirm or esc to cancel\n› 1. Yes, proceed\n",
            "• Working (17s • esc to interrupt)\nWhat token should be used?\nType your answer\nenter submit   ⌃] skip   ⇧→ main prompt\n",
        ] {
            assert_eq!(
                scan_codex_controls(screen).await,
                (AgentState::Blocked, true),
                "{screen}"
            );
        }
    }

    fn feed_pty(runtime: &super::super::TerminalRuntime, bytes: &[u8]) {
        runtime.test_process_pty_bytes(bytes);
        // Match the production read callback, including escape-only reads.
        super::super::detection_policy::observe_detection_content_change(
            bytes,
            &runtime.detection_content_seq,
        );
    }

    async fn assert_pty_activity_keeps_working(initial: &[u8], update: &[u8]) -> (String, String) {
        let (runtime, mut writes) = super::super::TerminalRuntime::test_with_channel(100, 30);
        runtime.set_detection_context(
            AgentKind::Kimi,
            true,
            None,
            Some(Box::new(|_: &str| {
                super::super::InputObservation::Unavailable
            })),
        );
        feed_pty(&runtime, initial);
        let initial_text = runtime.detection_text();
        let (events, _received) = mpsc::channel(16);
        let task = DetectionTask {
            pane_id: runtime.pane_id,
            child_pid: runtime.child_pid.clone(),
            terminal: runtime.terminal.clone(),
            state_events: events,
            detection_content_seq: runtime.detection_content_seq.clone(),
            managed_launch_pending: runtime.managed_launch_pending.clone(),
            detection_context: runtime.detection_context.clone(),
            screen_detection: runtime.screen_detection.clone(),
            render_notify: Arc::new(Notify::new()),
            render_dirty: Arc::new(RenderSignal::default()),
            kimi_code_home: Arc::new(Mutex::new(None)),
        };
        let started = Instant::now();
        let mut status = DetectionState::new(Some(AgentKind::Kimi));
        status.state = AgentState::Working;
        status.last_visible_idle = false;
        for elapsed_ms in [0, 100, 200, 300, 800, 900, 1000, 1100] {
            if elapsed_ms > 0 {
                feed_pty(&runtime, update);
            }
            task.scan_screen(
                &mut status,
                Some(AgentKind::Kimi),
                false,
                false,
                false,
                started + Duration::from_millis(elapsed_ms),
            )
            .await;
            assert_eq!(
                status.state,
                AgentState::Working,
                "raw PTY activity at {elapsed_ms}ms must preserve Working"
            );
        }
        // Scans without any new reads must allow the hold and confirmations to expire.
        for elapsed_ms in [1800, 1900, 2000, 2100] {
            task.scan_screen(
                &mut status,
                Some(AgentKind::Kimi),
                false,
                false,
                false,
                started + Duration::from_millis(elapsed_ms),
            )
            .await;
        }
        assert_eq!(
            status.state,
            AgentState::Blocked,
            "quiet output must not renew Working"
        );
        assert!(writes.try_recv().is_err());
        (initial_text, runtime.detection_text())
    }

    #[tokio::test]
    async fn partial_frame_cache_retries_do_not_renew_pty_activity() {
        let (runtime, mut writes) = super::super::TerminalRuntime::test_with_channel(100, 30);
        runtime.set_detection_context(
            AgentKind::Kimi,
            true,
            None,
            Some(Box::new(|_: &str| {
                super::super::InputObservation::Unavailable
            })),
        );
        feed_pty(&runtime, b"Tool output is still arriving\r\n\x1b[?2026h");
        let (events, _received) = mpsc::channel(16);
        let task = DetectionTask {
            pane_id: runtime.pane_id,
            child_pid: runtime.child_pid.clone(),
            terminal: runtime.terminal.clone(),
            state_events: events,
            detection_content_seq: runtime.detection_content_seq.clone(),
            managed_launch_pending: runtime.managed_launch_pending.clone(),
            detection_context: runtime.detection_context.clone(),
            screen_detection: runtime.screen_detection.clone(),
            render_notify: Arc::new(Notify::new()),
            render_dirty: Arc::new(RenderSignal::default()),
            kimi_code_home: Arc::new(Mutex::new(None)),
        };
        let started = Instant::now();
        let mut status = DetectionState::new(Some(AgentKind::Kimi));
        status.state = AgentState::Working;
        for elapsed_ms in [0, 100, 200, 1800, 1900, 2000, 2100] {
            task.scan_screen(
                &mut status,
                Some(AgentKind::Kimi),
                false,
                false,
                false,
                started + Duration::from_millis(elapsed_ms),
            )
            .await;
            assert_eq!(
                status.last_pty_activity_at,
                Some(started),
                "a cache retry without bytes must not renew Working activity"
            );
            assert!(runtime
                .cached_screen_detection(Some(AgentKind::Kimi))
                .is_none());
        }
        assert_eq!(
            status.state,
            AgentState::Blocked,
            "quiet partial-frame retries must allow the Working hold to expire"
        );
        assert!(writes.try_recv().is_err());
    }

    #[tokio::test]
    async fn pty_activity_keeps_an_existing_working_turn_working() {
        let (before, after) = assert_pty_activity_keeps_working(
            b"Tool output is still arriving\r\n",
            b"More tool output\r\n",
        )
        .await;
        assert_ne!(before, after);
    }

    #[tokio::test]
    async fn raw_pty_activity_keeps_working_when_detection_text_is_unchanged() {
        let (before, after) =
            assert_pty_activity_keeps_working(b"Tool output is still arriving\r\n", b"\x1b[31m")
                .await;
        assert_eq!(
            before, after,
            "ANSI-only reads leave normalized text unchanged"
        );
    }

    #[tokio::test]
    async fn a_matched_dialog_waits_for_pty_output_to_go_quiet() {
        let (before, after) = assert_pty_activity_keeps_working(
            b"Trust this folder?\r\nTrust and continue\r\n",
            b"\x1b[31m",
        )
        .await;
        assert_eq!(before, after);
    }

    #[tokio::test]
    async fn a_plain_shell_does_not_inherit_an_exited_agents_obligation() {
        let (runtime, mut writes) = super::super::TerminalRuntime::test_with_channel(100, 30);
        runtime.set_detection_context(
            AgentKind::Kimi,
            true,
            None,
            Some(Box::new(|_: &str| {
                super::super::InputObservation::Unavailable
            })),
        );
        runtime.test_process_pty_bytes(b"$ ");
        assert_eq!(
            runtime
                .test_scan_detection_context_for_agent(None, AgentState::Unknown)
                .await,
            (AgentState::Unknown, false)
        );
        assert!(writes.try_recv().is_err());
    }
}
