//! One host-output owner. Producers retain semantic frames, never encoded diffs.
mod metrics;
mod queue;
mod routing;
#[cfg(test)]
#[path = "tests/output_test.rs"]
mod tests;

use crate::protocol::{
    ansi::{frame_with_drawn_cursor, BlitEncoder},
    wire::{CursorState, FrameData, PaneSurfacePatchRow},
};
use metrics::OutputMetrics;
use queue::{Command, Feedback, Frame, Handle, Patch, Shared, WriteOutcome};
pub(in crate::client) use routing::{busy, stdout, suspend};
use std::{
    io::{self, Write},
    panic::{catch_unwind, AssertUnwindSafe},
    sync::Arc,
    thread::JoinHandle,
};

pub(in crate::client) struct TerminalOutput {
    handle: Handle,
    worker: Option<JoinHandle<()>>,
    latest: Option<FrameData>,
    sequence: u64,
    invalidate: bool,
}

impl TerminalOutput {
    pub(in crate::client) fn start() -> io::Result<Self> {
        Self::spawn(io::stdout(), &metrics::OUTPUT, || {
            crate::platform::terminal_grid_size()
                .ok()
                .filter(|&(cols, rows)| cols > 0 && rows > 0)
        })
    }

    #[cfg(test)]
    pub(in crate::client) fn with_writer(writer: impl Write + Send + 'static) -> io::Result<Self> {
        Self::with_metrics(writer, &metrics::OUTPUT)
    }

    #[cfg(test)]
    pub(in crate::client) fn wait_idle(&self) {
        self.handle.wait_idle();
    }

    #[cfg(test)]
    fn with_metrics(
        writer: impl Write + Send + 'static,
        metrics: &'static OutputMetrics,
    ) -> io::Result<Self> {
        Self::spawn(writer, metrics, || None)
    }

    fn spawn(
        writer: impl Write + Send + 'static,
        metrics: &'static OutputMetrics,
        host_grid: impl Fn() -> Option<(u16, u16)> + Send + 'static,
    ) -> io::Result<Self> {
        let handle = Handle(Arc::new(Shared::new(metrics)));
        let owner = handle.clone();
        let worker = std::thread::Builder::new()
            .name("host-output".into())
            .spawn(move || run(writer, &owner, host_grid))?;
        Ok(Self {
            handle,
            worker: Some(worker),
            latest: None,
            sequence: 0,
            invalidate: false,
        })
    }

    pub(in crate::client) fn route(&self) -> routing::Route {
        routing::Route::new(self.handle.clone())
    }

    pub(in crate::client) fn invalidate(&mut self) {
        self.handle.invalidate_frames();
        self.reset_baseline();
    }

    fn reset_baseline(&mut self) {
        self.invalidate = true;
        self.latest = None;
    }

    #[cfg(test)]
    pub(in crate::client) fn frame(
        &mut self,
        frame: FrameData,
        repaint: bool,
        drawn_cursor: bool,
    ) -> io::Result<()> {
        self.submit(frame, repaint, drawn_cursor, None, None)
    }

    pub(in crate::client) fn frame_with_input_trace(
        &mut self,
        frame: FrameData,
        repaint: bool,
        drawn_cursor: bool,
        input_trace: Option<crate::client::perf::InputTrace>,
    ) -> io::Result<()> {
        self.submit(frame, repaint, drawn_cursor, None, input_trace)
    }

    fn submit(
        &mut self,
        frame: FrameData,
        repaint: bool,
        drawn_cursor: bool,
        patch: Option<Patch>,
        input_trace: Option<crate::client::perf::InputTrace>,
    ) -> io::Result<()> {
        self.handle.check_frame(&frame)?;
        let mut latest = frame.clone();
        latest.graphics.clear();
        self.sequence = self.sequence.wrapping_add(1);
        self.handle.push_traced(
            Command::Frame(Frame {
                data: frame,
                repaint,
                invalidate: self.invalidate,
                drawn_cursor,
                sequence: self.sequence,
                epoch: self.handle.frame_epoch(),
                patch,
            }),
            input_trace,
        )?;
        self.latest = Some(latest);
        self.invalidate = false;
        Ok(())
    }

    pub(in crate::client) fn patch(
        &mut self,
        rows: &[PaneSurfacePatchRow],
        cursor: Option<CursorState>,
        drawn_cursor: bool,
    ) -> io::Result<bool> {
        let Some(mut frame) = self.latest.clone() else {
            return Ok(false);
        };
        for row in rows {
            if row.y >= frame.height
                || usize::from(row.x) + row.cells.len() > usize::from(frame.width)
            {
                return Ok(false);
            }
            let start = usize::from(row.y) * usize::from(frame.width) + usize::from(row.x);
            let Some(target) = frame.cells.get_mut(start..start + row.cells.len()) else {
                return Ok(false);
            };
            target.clone_from_slice(&row.cells);
        }
        frame.cursor = cursor.clone();
        self.submit(
            frame,
            false,
            drawn_cursor,
            Some(Patch {
                base: self.sequence,
                rows: rows.to_vec(),
                cursor,
            }),
            None,
        )?;
        Ok(true)
    }

    pub(in crate::client) fn graphics(&self, bytes: &[u8]) -> io::Result<()> {
        self.handle.push(Command::Graphics(bytes.to_vec()))
    }

    /// An encoded legacy frame is a lossless barrier, including its cursor effects.
    pub(in crate::client) fn terminal_bytes(&mut self, bytes: Vec<u8>) -> io::Result<()> {
        self.reset_baseline();
        self.handle.push(Command::EncodedFrame(bytes))
    }

    pub(in crate::client) fn feedback(&mut self) -> io::Result<Feedback> {
        let feedback = self.handle.feedback()?;
        if feedback.discarded_frame {
            self.reset_baseline();
        }
        Ok(feedback)
    }

    pub(in crate::client) fn finish(&mut self) -> io::Result<()> {
        self.handle.close();
        if let Some(worker) = self.worker.take() {
            if worker.join().is_err() {
                return Err(io::Error::other("host output owner panicked"));
            }
        }
        self.handle.check()
    }
}

impl Drop for TerminalOutput {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

fn run(mut writer: impl Write, handle: &Handle, host_grid: impl Fn() -> Option<(u16, u16)>) {
    let mut encoder = BlitEncoder::new();
    let mut sequence = 0;
    while let Some(command) = handle.next() {
        let result = catch_unwind(AssertUnwindSafe(|| {
            write_command(
                &mut writer,
                &mut encoder,
                &mut sequence,
                &command.command,
                command.input_trace,
                handle,
                &host_grid,
            )
        }))
        .unwrap_or_else(|_| Err(io::Error::other("host output owner panicked")));
        handle.complete(command, result);
    }
}

fn write_command(
    writer: &mut impl Write,
    encoder: &mut BlitEncoder,
    sequence: &mut u64,
    command: &Command,
    input_trace: Option<crate::client::perf::InputTrace>,
    handle: &Handle,
    host_grid: &impl Fn() -> Option<(u16, u16)>,
) -> io::Result<WriteOutcome> {
    let metrics = handle.0.metrics;
    match command {
        Command::Frame(request) => {
            if request.epoch != handle.frame_epoch() {
                return Ok(WriteOutcome::DiscardedBeforeWrite);
            }
            // Query at the write boundary, including during the interval
            // before the resize event reaches the UI.
            let is_current = || {
                host_grid().is_none_or(|size| size == (request.data.width, request.data.height))
                    && request.epoch == handle.frame_epoch()
            };
            if !request.repaint && !request.invalidate {
                if let Some(patch) = request
                    .patch
                    .as_ref()
                    .filter(|patch| patch.base == *sequence)
                {
                    match write_patch(
                        writer,
                        encoder,
                        patch,
                        request.drawn_cursor,
                        metrics,
                        is_current,
                    )? {
                        PatchOutcome::Presented => {
                            *sequence = request.sequence;
                            return Ok(WriteOutcome::Presented(false));
                        }
                        PatchOutcome::NeedsFrame => {}
                        PatchOutcome::Stale => return Ok(WriteOutcome::DiscardedBeforeWrite),
                    }
                }
            }
            let encode = metrics.frame.encode.start();
            if request.invalidate {
                encoder.invalidate();
            }
            let frame = if request.drawn_cursor {
                frame_with_drawn_cursor(request.data.clone())
            } else {
                request.data.clone()
            };
            let cleared = encoder.clears_before(&frame);
            let encoded = if request.drawn_cursor {
                encoder.encode_with_suppressed_visible_cursor(&frame, request.repaint)
            } else {
                encoder.encode(&frame, request.repaint)
            };
            drop(encode);
            if !is_current() {
                encoder.invalidate();
                return Ok(WriteOutcome::DiscardedBeforeWrite);
            }
            metrics.frame.encoded_bytes.add(
                encoded.bytes.len() as u64
                    + frame.graphics.len() as u64
                    + if frame.graphics.is_empty() { 0 } else { 4 },
            );
            {
                let _write = metrics.frame.write.start();
                super::frame_output::write_encoded_frame_with_graphics(
                    &mut *writer,
                    &encoded.bytes,
                    &frame.graphics,
                )?;
            }
            {
                let _flush = metrics.frame.flush.start();
                writer.flush()?;
            }
            if let Some(trace) = input_trace {
                crate::client::perf::complete_input_trace(trace, std::time::Instant::now());
            }
            if !is_current() {
                encoder.invalidate();
                return Ok(WriteOutcome::FlushedOrNonFrame);
            }
            // The only baseline commit: all bytes and the flush succeeded.
            encoder.commit(frame, encoded);
            *sequence = request.sequence;
            Ok(WriteOutcome::Presented(cleared))
        }
        Command::EncodedFrame(bytes) | Command::Bytes(bytes) => {
            // Legacy frames arrive encoded; only their actual owner I/O is
            // measured. Terminal effects share the FIFO without being frames.
            let operation = matches!(command, Command::EncodedFrame(_)).then_some(&metrics.frame);
            if let Some(operation) = operation {
                operation.encoded_bytes.add(bytes.len() as u64);
            }
            super::frame_output::record_received_kitty_graphics(bytes);
            let write = operation.map(|operation| operation.write.start());
            writer.write_all(bytes)?;
            drop(write);
            let _flush = operation.map(|operation| operation.flush.start());
            writer.flush()?;
            Ok(WriteOutcome::FlushedOrNonFrame)
        }
        Command::Graphics(bytes) => {
            super::frame_output::write_encoded_frame_with_graphics(&mut *writer, &[], bytes)?;
            writer.flush()?;
            Ok(WriteOutcome::FlushedOrNonFrame)
        }
    }
}

enum PatchOutcome {
    Presented,
    NeedsFrame,
    Stale,
}

fn write_patch(
    writer: &mut impl Write,
    encoder: &mut BlitEncoder,
    patch: &Patch,
    drawn_cursor: bool,
    metrics: &'static OutputMetrics,
    is_current: impl Fn() -> bool,
) -> io::Result<PatchOutcome> {
    let encode = metrics.patch.encode.start();
    let rows = if drawn_cursor {
        let Some(rows) = encoder.patch_rows_with_drawn_cursor(&patch.rows, patch.cursor.as_ref())
        else {
            return Ok(PatchOutcome::NeedsFrame);
        };
        rows
    } else {
        patch.rows.clone()
    };
    let Some(encoded) = encoder.encode_patch(&rows, patch.cursor.clone(), drawn_cursor) else {
        return Ok(PatchOutcome::NeedsFrame);
    };
    drop(encode);
    if !is_current() {
        encoder.invalidate();
        return Ok(PatchOutcome::Stale);
    }
    metrics.patch.encoded_bytes.add(encoded.bytes.len() as u64);
    {
        let _write = metrics.patch.write.start();
        writer.write_all(&encoded.bytes)?;
    }
    {
        let _flush = metrics.patch.flush.start();
        writer.flush()?;
    }
    if !is_current() {
        encoder.invalidate();
        return Ok(PatchOutcome::Stale);
    }
    if !encoder.commit_patch(&rows, patch.cursor.clone(), encoded) {
        return Err(io::Error::other("host output patch baseline lost"));
    }
    Ok(PatchOutcome::Presented)
}
