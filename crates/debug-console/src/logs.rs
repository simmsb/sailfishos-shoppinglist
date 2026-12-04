//! Captures tracing output into a channel so the TUI can show it, with a filter
//! that can be swapped at runtime.

use std::io;

use tokio::sync::mpsc;
use tracing::Level;
use tracing_subscriber::{
    EnvFilter, Registry,
    fmt::{MakeWriter, time::ChronoLocal},
    layer::SubscriberExt as _,
    reload,
    util::SubscriberInitExt as _,
};

pub const DEFAULT_FILTER: &str = "warn,shoppinglist_core=info,debug_console=info";

pub struct Filter {
    handle: reload::Handle<EnvFilter, Registry>,
    current: String,
}

impl Filter {
    pub fn current(&self) -> &str {
        &self.current
    }

    pub fn set(&mut self, directives: &str) -> Result<(), String> {
        let filter = EnvFilter::try_new(directives).map_err(|err| err.to_string())?;
        self.handle.reload(filter).map_err(|err| err.to_string())?;
        self.current = directives.to_owned();
        Ok(())
    }
}

/// Installs the global subscriber. Every formatted event is sent down the
/// returned channel, nothing is written to the terminal.
pub fn init() -> (Filter, mpsc::UnboundedReceiver<String>) {
    let initial = std::env::var("RUST_LOG")
        .ok()
        .filter(|directives| EnvFilter::try_new(directives).is_ok())
        .unwrap_or_else(|| DEFAULT_FILTER.to_owned());
    let (filter, handle) = reload::Layer::new(EnvFilter::new(&initial));
    let (tx, rx) = mpsc::unbounded_channel();

    tracing_subscriber::registry()
        .with(filter)
        .with(
            tracing_subscriber::fmt::layer()
                .pretty()
                .with_ansi(false)
                .with_timer(ChronoLocal::new("%H:%M:%S%.3f".to_owned()))
                .with_writer(ChannelWriter { tx }),
        )
        .init();

    (
        Filter {
            handle,
            current: initial,
        },
        rx,
    )
}

/// Pulls the level back out of a line formatted by the fmt layer
/// (`<time> <LEVEL> <target>: <message>`).
pub fn level_of(line: &str) -> Option<Level> {
    line.split_whitespace().nth(1)?.parse().ok()
}

struct ChannelWriter {
    tx: mpsc::UnboundedSender<String>,
}

impl<'a> MakeWriter<'a> for ChannelWriter {
    type Writer = EventWriter;

    fn make_writer(&'a self) -> EventWriter {
        EventWriter {
            tx: self.tx.clone(),
            buf: Vec::new(),
        }
    }
}

/// The fmt layer makes one writer per event, so the event is sent when the
/// writer is dropped.
struct EventWriter {
    tx: mpsc::UnboundedSender<String>,
    buf: Vec<u8>,
}

impl io::Write for EventWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for EventWriter {
    fn drop(&mut self) {
        if self.buf.is_empty() {
            return;
        }
        let text = String::from_utf8_lossy(&self.buf);
        let _ = self.tx.send(text.trim_end().to_owned());
    }
}
