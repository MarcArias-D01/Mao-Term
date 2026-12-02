//! PTY wrapper that scans the output for shell-integration sequences before
//! `alacritty_terminal` parses it (its parser drops OSC 133/7), and marks the
//! prompts that redraw themselves (`prompt_mark`).

use std::io;
use std::sync::Arc;

use alacritty_terminal::event::{OnResize, WindowSize};
use alacritty_terminal::tty::{self, ChildEvent, EventedPty, EventedReadWrite};
use polling::{Event, PollMode, Poller};

use crate::osc::{OscScanner, ShellEvent};
use crate::prompt_mark::{PromptId, PromptMarker};

pub(crate) type ShellSink = Arc<dyn Fn(ShellEvent) + Send + Sync>;

pub(crate) struct ScanningPty {
    inner: tty::Pty,
    scanner: OscScanner,
    sink: ShellSink,
    marker: PromptMarker,
}

impl ScanningPty {
    pub(crate) fn new(inner: tty::Pty, sink: ShellSink, prompt: PromptId) -> Self {
        Self {
            inner,
            scanner: OscScanner::default(),
            sink,
            marker: PromptMarker::new(prompt),
        }
    }
}

impl io::Read for ScanningPty {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        // A `133` mark cut by the previous read goes first (already scanned).
        let held = self.marker.take_held();
        if held.len() >= buf.len() {
            // No room to complete it: pass it on unchanged.
            let n = buf.len();
            buf.copy_from_slice(&held[..n]);
            self.marker.hold(held[n..].to_vec());
            return Ok(n);
        }
        let h = held.len();
        buf[..h].copy_from_slice(&held);
        let n = match self.inner.reader().read(&mut buf[h..]) {
            Ok(0) => return Ok(h),
            Ok(n) => n,
            Err(e) => {
                self.marker.hold(held);
                return Err(e);
            }
        };
        let sink = &self.sink;
        self.scanner.feed(&buf[h..h + n], |event| sink(event));
        match self.marker.rewrite(&mut buf[..h + n]) {
            // All of it is a cut mark: nothing to parse until the rest comes.
            0 => Err(io::ErrorKind::WouldBlock.into()),
            pass => Ok(pass),
        }
    }
}

// SAFETY: `register` is `unsafe` in the trait because the registered sources must
// outlive their registration; we only forward to the wrapped PTY, which owns them
// for as long as this wrapper (and thus the event loop holding it) lives.
#[allow(unsafe_code)]
impl EventedReadWrite for ScanningPty {
    type Reader = Self;
    type Writer = <tty::Pty as EventedReadWrite>::Writer;

    unsafe fn register(
        &mut self,
        poll: &Arc<Poller>,
        event: Event,
        mode: PollMode,
    ) -> io::Result<()> {
        // SAFETY: see the impl comment above.
        unsafe { self.inner.register(poll, event, mode) }
    }

    fn reregister(&mut self, poll: &Arc<Poller>, event: Event, mode: PollMode) -> io::Result<()> {
        self.inner.reregister(poll, event, mode)
    }

    fn deregister(&mut self, poll: &Arc<Poller>) -> io::Result<()> {
        self.inner.deregister(poll)
    }

    fn reader(&mut self) -> &mut Self::Reader {
        self
    }

    fn writer(&mut self) -> &mut Self::Writer {
        self.inner.writer()
    }
}

impl EventedPty for ScanningPty {
    fn next_child_event(&mut self) -> Option<ChildEvent> {
        self.inner.next_child_event()
    }
}

impl OnResize for ScanningPty {
    fn on_resize(&mut self, window_size: WindowSize) {
        self.inner.on_resize(window_size);
    }
}
