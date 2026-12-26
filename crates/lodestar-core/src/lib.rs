// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

#![doc = include_str!("../README.md")]

pub use audio::{RxAudioError, RxAudioPipeline, RxStreamEnd, RxStreamStats};
pub use cat::{CatCommand, CatResponse, encode_cat, parse_cat_line};
pub use mcp::{
    McpD75SchemaTarget, McpError, McpPage, McpReplies, PcOutputInterface,
    ReflectorTerminalSettings, build_enter_cmd, build_exit_cmd, build_read_page_cmd, byte_of,
    mcp_d75_schema_target, mcp_replies, page_of, reflector_terminal_settings,
};
pub use mmdvm::{
    RadioFrame, RadioFrameReader, mmdvm_end_frame, mmdvm_get_version_probe, mmdvm_header_frame,
    mmdvm_voice_frame,
};
pub use reflector::{
    DirectoryEntry, DirectorySource, Reflector, ReflectorProtocol, default_reflectors,
    merge_directories,
};
pub use session::{
    DisconnectCause, ReflectorConnectionCandidate, ReflectorConnectionConfig, ReflectorError,
    ReflectorSession, VoiceEndCause, fetch_dplus_directory,
};
pub use slow_data::GpsPosition;
pub use tracing_layer::init_tracing;
pub use uniffi_scaffolding::*;
pub use wire::{VoiceSequence, VoiceStreamId, WireValueError};

#[forbid(unsafe_code)]
pub mod audio;
#[forbid(unsafe_code)]
pub mod cat;
#[forbid(unsafe_code)]
pub mod mcp;
#[forbid(unsafe_code)]
pub mod mmdvm;
#[forbid(unsafe_code)]
pub mod reflector;
#[forbid(unsafe_code)]
pub mod session;
#[forbid(unsafe_code)]
pub mod slow_data;
#[cfg(test)]
#[forbid(unsafe_code)]
mod thd75_agreement;
#[forbid(unsafe_code)]
mod wire;

/// The code that `UniFFI` generates from `lodestar.udl`.
#[expect(
    clippy::large_const_arrays,
    reason = "the generated code turns its buffer of 32 KiB into an array at compile time"
)]
mod uniffi_scaffolding {
    use crate::{
        CatCommand, CatResponse, Reflector, ReflectorProtocol, default_reflectors, encode_cat,
        parse_cat_line, version,
    };

    uniffi::include_scaffolding!("lodestar");
}

/// Return the version of this library, such as `0.1.0`.
#[must_use]
pub fn version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

/// How important a log message is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LogLevel {
    /// Every small step.
    Trace,
    /// Details for a developer.
    Debug,
    /// Normal operation.
    Info,
    /// Something went wrong, and the library goes on.
    Warn,
    /// Something failed.
    Error,
}

/// Takes the log messages of the library.
///
/// The app writes a class for it and passes an object of that class to
/// `init_tracing`.
#[uniffi::export(rust, foreign)]
pub trait LogSink: Send + Sync + std::fmt::Debug {
    /// Take one message.
    ///
    /// - `target` is the part of the library that logs, mostly the path of a Rust
    ///   module, such as `dstar_gateway::tokio_shell`.
    /// - `message` is the text, followed by further values as `name=value`.
    ///
    /// The thread that logs waits for the return, and several threads can call at
    /// the same time. Return quickly, and call nothing of this library from here,
    /// because that can log again.
    fn log(&self, level: LogLevel, target: String, message: String);
}

/// Passes the messages of `tracing` on to the app.
mod tracing_layer {
    use super::{LogLevel, LogSink};
    use std::fmt::Write as _;
    use std::sync::Arc;
    use tracing::Event;
    use tracing::field::{Field, Visit};
    use tracing_subscriber::Layer;
    use tracing_subscriber::layer::Context;
    use tracing_subscriber::registry::LookupSpan;

    /// Passes each message that the filter selects on to the sink.
    struct SinkLayer {
        sink: Arc<dyn LogSink>,
    }

    impl SinkLayer {
        #[must_use]
        fn new(sink: Arc<dyn LogSink>) -> Self {
            Self { sink }
        }
    }

    /// Pass the log messages of the library to `sink` from now on.
    ///
    /// The first call counts, and a later one does nothing. The environment
    /// variable `RUST_LOG` selects the messages. Without it, `info` and everything
    /// more important comes from all parts, and also `debug` from `lodestar_core`,
    /// `dstar_gateway_core` and `dstar_gateway`.
    #[uniffi::export]
    pub fn init_tracing(sink: Arc<dyn LogSink>) {
        use tracing_subscriber::EnvFilter;
        use tracing_subscriber::layer::SubscriberExt as _;
        use tracing_subscriber::util::SubscriberInitExt as _;

        let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            EnvFilter::new("info,lodestar_core=debug,dstar_gateway_core=debug,dstar_gateway=debug")
        });
        drop(
            tracing_subscriber::registry()
                .with(filter)
                .with(SinkLayer::new(sink))
                .try_init(),
        );
    }

    impl std::fmt::Debug for SinkLayer {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("SinkLayer").finish_non_exhaustive()
        }
    }

    impl<S> Layer<S> for SinkLayer
    where
        S: tracing::Subscriber + for<'a> LookupSpan<'a>,
    {
        fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
            let meta = event.metadata();
            let level = match *meta.level() {
                tracing::Level::TRACE => LogLevel::Trace,
                tracing::Level::DEBUG => LogLevel::Debug,
                tracing::Level::INFO => LogLevel::Info,
                tracing::Level::WARN => LogLevel::Warn,
                tracing::Level::ERROR => LogLevel::Error,
            };
            let mut collector = MessageCollector(String::new());
            event.record(&mut collector);
            self.sink.log(level, meta.target().to_owned(), collector.0);
        }
    }

    /// The text of a message with its other values behind it.
    struct MessageCollector(String);
    impl Visit for MessageCollector {
        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            if field.name() == "message" {
                let _ = write!(self.0, "{value:?}");
            } else if !self.0.is_empty() {
                let _ = write!(self.0, " {}={value:?}", field.name());
            } else {
                let _ = write!(self.0, "{}={value:?}", field.name());
            }
        }

        fn record_str(&mut self, field: &Field, value: &str) {
            if field.name() == "message" {
                self.0.push_str(value);
            } else if !self.0.is_empty() {
                let _ = write!(self.0, " {}={value}", field.name());
            } else {
                let _ = write!(self.0, "{}={value}", field.name());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::version;

    #[test]
    fn version_matches_cargo_pkg_version() {
        assert_eq!(version(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn version_is_semver_shape() {
        let v = version();
        let parts: Vec<&str> = v.split('.').collect();
        assert!(
            parts.len() == 3 && parts.iter().all(|p| p.chars().all(|c| c.is_ascii_digit())),
            "version {v:?} is not a three-part numeric semver"
        );
    }
}
