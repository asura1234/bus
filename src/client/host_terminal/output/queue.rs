use super::metrics::OutputMetrics;
use crate::protocol::wire::{CellData, CursorState, FrameData, PaneSurfacePatchRow};
use std::{
    collections::{BTreeSet, VecDeque},
    io,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Condvar, Mutex, MutexGuard,
    },
    time::Instant,
};

// Includes the command currently being encoded/written. The semantic baseline
// and latest desired frame are each separately bounded by the same frame cap.
const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_COMMANDS: usize = 256;

pub(super) struct Frame {
    pub(super) data: FrameData,
    pub(super) repaint: bool,
    pub(super) invalidate: bool,
    pub(super) drawn_cursor: bool,
    pub(super) sequence: u64,
    pub(super) epoch: u64,
    pub(super) patch: Option<Patch>,
}

pub(super) struct Patch {
    pub(super) base: u64,
    pub(super) rows: Vec<PaneSurfacePatchRow>,
    pub(super) cursor: Option<CursorState>,
}

pub(super) enum Command {
    Frame(Frame),
    EncodedFrame(Vec<u8>),
    Bytes(Vec<u8>),
    Graphics(Vec<u8>),
}

impl Command {
    fn cost(&self) -> usize {
        match self {
            Self::Frame(frame) => {
                frame_cost(&frame.data).saturating_add(frame.patch.as_ref().map_or(0, |p| {
                    p.rows
                        .iter()
                        .map(|r| {
                            r.cells.len() * std::mem::size_of::<CellData>()
                                + r.cells.iter().map(|c| c.symbol.len()).sum::<usize>()
                        })
                        .sum()
                }))
            }
            Self::EncodedFrame(bytes) | Self::Bytes(bytes) | Self::Graphics(bytes) => bytes.len(),
        }
        .saturating_add(std::mem::size_of::<Self>())
    }
}

fn frame_cost(frame: &FrameData) -> usize {
    frame
        .cells
        .len()
        .saturating_mul(std::mem::size_of::<CellData>())
        .saturating_add(
            frame
                .cells
                .iter()
                .map(|cell| cell.symbol.len())
                .sum::<usize>(),
        )
        .saturating_add(
            frame
                .hyperlinks
                .len()
                .saturating_mul(std::mem::size_of::<String>()),
        )
        .saturating_add(frame.hyperlinks.iter().map(String::len).sum::<usize>())
        .saturating_add(frame.graphics.len())
}

pub(super) struct Queued {
    pub(super) command: Command,
    pub(super) input_trace: Option<crate::client::perf::InputTrace>,
    cost: usize,
    since: Instant,
}

#[derive(Default)]
pub(in crate::client) struct Feedback {
    pub(in crate::client) cleared: Option<bool>,
    pub(in crate::client) discarded_frame: bool,
    /// Oldest unflushed input trace returned when a frame was discarded before writing.
    pub(in crate::client) discarded_input_trace: Option<crate::client::perf::InputTrace>,
    /// Some, even with no Kitty IDs, records a discarded graphics transaction.
    pub(in crate::client) discarded_graphics: Option<BTreeSet<u32>>,
}

pub(super) enum WriteOutcome {
    /// Frame written, flushed, and committed (`bool` = screen cleared).
    Presented(bool),
    /// Discarded before writing/flushing (stale epoch or mismatched host grid).
    DiscardedBeforeWrite,
    /// Flushed to stdout, then invalidated after flush (or non-frame command).
    FlushedOrNonFrame,
}

#[derive(Default)]
struct State {
    pending: VecDeque<Queued>,
    bytes: usize,
    active: Option<Instant>,
    closed: bool,
    error: Option<(io::ErrorKind, String)>,
    write_failed: bool,
    feedback: Feedback,
    #[cfg(test)]
    presented: u64,
}

pub(super) struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    frame_epoch: AtomicU64,
    pub(super) metrics: &'static OutputMetrics,
}

impl Shared {
    pub(super) fn new(metrics: &'static OutputMetrics) -> Self {
        Self {
            state: Mutex::new(State::default()),
            wake: Condvar::new(),
            frame_epoch: AtomicU64::new(0),
            metrics,
        }
    }
}
#[derive(Clone)]
pub(super) struct Handle(pub(super) Arc<Shared>);

impl Handle {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(super) fn invalidate_frames(&self) {
        self.0.frame_epoch.fetch_add(1, Ordering::AcqRel);
    }

    pub(super) fn frame_epoch(&self) -> u64 {
        self.0.frame_epoch.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(super) fn snapshot(&self) -> (usize, usize, u64) {
        let state = self.lock();
        (state.pending.len(), state.bytes, state.presented)
    }

    pub(super) fn check(&self) -> io::Result<()> {
        check(&self.lock())
    }

    pub(super) fn check_frame(&self, frame: &FrameData) -> io::Result<()> {
        // Also bound worst-case ANSI expansion before the encoder allocates:
        // each cell can change style/cursor/link, and can emit its full URI.
        // Maximal SGR is 58 bytes, CUP 14, and OSC 8 close/open framing 14.
        // Keep headroom without rejecting ordinary large host windows.
        let ansi_bound = frame.cells.iter().fold(256usize, |size, cell| {
            size.saturating_add(96)
                .saturating_add(cell.symbol.len())
                .saturating_add(
                    cell.hyperlink
                        .and_then(|index| frame.hyperlinks.get(index as usize))
                        .map_or(0, |url| url.len().saturating_mul(2)),
                )
        });
        if frame_cost(frame) > MAX_BYTES / 2 || ansi_bound > MAX_BYTES / 2 {
            return self.fail(io::Error::other("host output frame exceeds memory limit"));
        }
        self.check()
    }

    pub(super) fn push(&self, command: Command) -> io::Result<()> {
        self.push_traced(command, None)
    }

    pub(super) fn push_traced(
        &self,
        mut command: Command,
        mut input_trace: Option<crate::client::perf::InputTrace>,
    ) -> io::Result<()> {
        let cost = command.cost();
        let mut state = self.lock();
        check(&state)?;
        if state.closed {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "host output closed",
            ));
        }
        if matches!(&command, Command::Frame(_)) {
            if let Some(discarded) = state.feedback.discarded_input_trace.take() {
                input_trace = Some(match input_trace {
                    Some(newer) => crate::client::perf::InputTrace::coalesce(discarded, newer),
                    None => discarded,
                });
            }
            if let Some(trace) = input_trace.as_mut() {
                trace.mark_admitted(Instant::now());
            }
        }
        // A graphics transaction is already encoded by the compositor. Retain
        // it, and never coalesce text across a terminal-effect barrier.
        let replace = matches!((&command, state.pending.back()),
            (Command::Frame(new), Some(Queued { command: Command::Frame(old), .. })) if
            new.data.graphics.is_empty() && old.data.graphics.is_empty()
            && (new.data.width, new.data.height) == (old.data.width, old.data.height));
        let retired = if replace {
            let old = state.pending.pop_back();
            if let (Command::Frame(new), Some(old_queued)) = (&mut command, old.as_ref()) {
                if let Command::Frame(old_frame) = &old_queued.command {
                    new.repaint |= old_frame.repaint;
                    new.invalidate |= old_frame.invalidate;
                }
                input_trace = match (old_queued.input_trace, input_trace) {
                    (Some(older), Some(newer)) => {
                        Some(crate::client::perf::InputTrace::coalesce(older, newer))
                    }
                    (Some(older), None) => Some(older),
                    (None, newer) => newer,
                };
            }
            if let Some(old) = &old {
                state.bytes -= old.cost;
            }
            old
        } else {
            None
        };
        if state.bytes.saturating_add(cost) > MAX_BYTES || state.pending.len() >= MAX_COMMANDS {
            state.error = Some((
                io::ErrorKind::OutOfMemory,
                "host output pending limit exceeded".into(),
            ));
            self.0.wake.notify_all();
            let error = check(&state);
            drop(state);
            drop(retired);
            return error;
        }
        let since = retired.as_ref().map_or_else(Instant::now, |old| old.since);
        state.bytes += cost;
        state.pending.push_back(Queued {
            command,
            input_trace,
            cost,
            since,
        });
        if replace {
            self.0.metrics.coalesced.add(1);
        }
        self.observe_age(&state);
        self.0.wake.notify_all();
        drop(state);
        // Destruction of superseded frame allocations never holds the mailbox.
        drop(retired);
        Ok(())
    }

    pub(super) fn busy(&self) -> bool {
        let state = self.lock();
        self.observe_age(&state);
        state.active.is_some()
            || !state.pending.is_empty()
            || state.feedback.discarded_frame
            || state.feedback.discarded_input_trace.is_some()
            || state.feedback.discarded_graphics.is_some()
    }

    pub(super) fn feedback(&self) -> io::Result<Feedback> {
        let mut state = self.lock();
        self.observe_age(&state);
        check(&state)?;
        Ok(std::mem::take(&mut state.feedback))
    }

    pub(super) fn wait_idle(&self) {
        let mut state = self.lock();
        while state.active.is_some() || (!state.pending.is_empty() && !state.write_failed) {
            state = self.0.wake.wait(state).unwrap_or_else(|p| p.into_inner());
        }
    }

    pub(super) fn close(&self) {
        self.lock().closed = true;
        self.0.wake.notify_all();
    }

    pub(super) fn fail(&self, error: io::Error) -> io::Result<()> {
        self.lock().error = Some((error.kind(), error.to_string()));
        self.0.wake.notify_all();
        Err(error)
    }

    pub(super) fn next(&self) -> Option<Queued> {
        let mut state = self.lock();
        loop {
            if state.write_failed {
                return None;
            }
            if let Some(command) = state.pending.pop_front() {
                state.active = Some(command.since);
                self.observe_age(&state);
                return Some(command);
            }
            if state.closed || state.error.is_some() {
                return None;
            }
            state = self.0.wake.wait(state).unwrap_or_else(|p| p.into_inner());
        }
    }

    pub(super) fn complete(&self, queued: Queued, result: io::Result<WriteOutcome>) {
        let discarded_images = match (&queued.command, &result) {
            (
                Command::Frame(frame),
                Ok(WriteOutcome::DiscardedBeforeWrite | WriteOutcome::FlushedOrNonFrame),
            ) if !frame.data.graphics.is_empty() => Some(
                super::super::frame_output::kitty_graphics_image_ids(&frame.data.graphics),
            ),
            _ => None,
        };
        let mut state = self.lock();
        state.active = None;
        state.bytes -= queued.cost;
        match result {
            Ok(WriteOutcome::Presented(cleared)) => {
                state.feedback.cleared = Some(state.feedback.cleared.unwrap_or(false) || cleared);
                #[cfg(test)]
                if let Command::Frame(frame) = &queued.command {
                    state.presented = frame.sequence;
                }
            }
            Ok(
                outcome @ (WriteOutcome::DiscardedBeforeWrite | WriteOutcome::FlushedOrNonFrame),
            ) => {
                if let Command::Frame(frame) = &queued.command {
                    if frame.epoch == self.frame_epoch() {
                        state.feedback.discarded_frame = true;
                    }
                    if matches!(outcome, WriteOutcome::DiscardedBeforeWrite) {
                        if let Some(trace) = queued.input_trace {
                            state.feedback.discarded_input_trace =
                                Some(match state.feedback.discarded_input_trace.take() {
                                    Some(older) => {
                                        crate::client::perf::InputTrace::coalesce(older, trace)
                                    }
                                    None => trace,
                                });
                        }
                    }
                }
                if let Some(ids) = discarded_images {
                    state
                        .feedback
                        .discarded_graphics
                        .get_or_insert_default()
                        .extend(ids);
                }
            }
            Err(error) => {
                state.write_failed = true;
                state.error = Some((error.kind(), error.to_string()));
            }
        }
        self.observe_age(&state);
        self.0.wake.notify_all();
        drop(state);
        drop(queued);
    }

    /// Includes the in-flight transaction until flush/ack. The active command
    /// or queue front is oldest, so this never walks the pending queue. UI
    /// feedback/ticks sample it even while the output worker is blocked.
    fn observe_age(&self, state: &State) {
        let since = (!state.write_failed)
            .then(|| {
                state
                    .active
                    .or_else(|| state.pending.front().map(|q| q.since))
            })
            .flatten();
        self.0
            .metrics
            .pending_age_ms
            .observe(since.map_or(0, |since| {
                u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)
            }));
    }
}

fn check(state: &State) -> io::Result<()> {
    match &state.error {
        Some((kind, message)) => Err(io::Error::new(*kind, message.clone())),
        None => Ok(()),
    }
}
