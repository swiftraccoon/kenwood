//! Plays D-STAR speech of a `DPlus` reflector, of a radio in Reflector Terminal
//! Mode, or of a recording.
//!
//! The sound of a reflector or a radio goes to stdout through a queue of 25
//! frames (half a second) and a thread, so that a slow player does not hold up
//! the link. If the queue is full, the program ends with an error.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufRead, BufReader, IsTerminal, Write};
use std::num::NonZeroU16;
use std::path::PathBuf;
use std::sync::mpsc::sync_channel;
use std::time::Duration;

use cli_console::aeprintln;
use dstar_gateway_core::{Callsign, DstarHeader, ENCODED_LEN};
use kenwood_thd75::{DstarGateway, EitherTransport, Error, LinkDiagnosis, PersistentMmdvm, Radio};
use mbelib_rs::AmbeDecoder;
use mmdvm::core::ModemMode;
use mmdvm::dstar::{DstarEvent, DstarModemConfig};

use self::reflector::Reflector;

mod controls;
mod reflector;

#[cfg(test)]
mod tests;

pub(super) type Failure = Box<dyn std::error::Error + Send + Sync>;

/// Sound of one voice frame: 160 samples of 16 bits, low byte first, for 20 ms.
type Audio = [u8; 320];

const LISTENING: &str = "Listening in D-STAR Terminal mode. Automatic echo is off.";
const TERMINAL_ACTIVE: &str = "Terminal mode remains active.";

/// Line for a call that begins.
fn announcement(origin: Callsign, destination: Callsign) -> String {
    let origin = origin.text().unwrap_or("unknown");
    let destination = destination.text().unwrap_or("unknown");
    format!("Receiving {origin} for {destination}.")
}

/// Decodes one call after the other and counts what it got.
#[derive(Default)]
struct Receiver {
    decoder: Option<AmbeDecoder>,
    calls: u64,
    frames: u64,
    losses: u64,
    filtered: u64,
    history: VecDeque<(Callsign, u64)>,
}

impl Receiver {
    /// Last line of a session.
    fn summary(&self) -> String {
        format!(
            "Received {} calls and {} voice frames. Losses {}.",
            self.calls, self.frames, self.losses
        )
    }

    /// Begin a call. Its decoder knows nothing of the calls before.
    fn start(&mut self, header: &DstarHeader) {
        self.calls = self.calls.saturating_add(1);
        if self.history.len() == 20 {
            let _old = self.history.pop_front();
        }
        self.history.push_back((header.my_call, 0));
        self.decoder = Some(AmbeDecoder::new());
        aeprintln!("{}", announcement(header.my_call, header.ur_call));
    }

    /// Return the sound of a voice frame, or nothing between two calls.
    fn decode(&mut self, ambe: &[u8; 9]) -> Option<Audio> {
        let samples = self.decoder.as_mut()?.decode_frame(ambe);
        if let Some((_, count)) = self.history.back_mut() {
            *count = count.saturating_add(1);
        }
        self.frames = self.frames.saturating_add(1);
        let mut audio = [0; 320];
        for (chunk, sample) in audio.as_chunks_mut::<2>().0.iter_mut().zip(samples) {
            *chunk = sample.to_le_bytes();
        }
        Some(audio)
    }

    /// Take an event of the radio and return the sound of a voice frame.
    ///
    /// After a loss there is no sound until the next header, because the decoder
    /// needs the frames before.
    fn consume(&mut self, event: &DstarEvent) -> Option<Audio> {
        match event {
            DstarEvent::VoiceStart(header) => self.start(header),
            DstarEvent::VoiceData(frame) => return self.decode(&frame.ambe),
            DstarEvent::VoiceEnd => self.decoder = None,
            DstarEvent::VoiceLost | DstarEvent::ProtocolViolation(_) => {
                if self.decoder.take().is_some() {
                    self.losses = self.losses.saturating_add(1);
                }
            }
            DstarEvent::EventsDropped { count } => {
                self.decoder = None;
                self.losses = self.losses.saturating_add(*count);
            }
            _ => {}
        }
        None
    }
}

#[cfg(target_os = "linux")]
async fn open(peer: &str) -> Result<EitherTransport, Failure> {
    Ok(EitherTransport::connect_rfcomm(peer.parse()?).await?)
}

#[cfg(target_os = "macos")]
fn open(peer: &str) -> Result<EitherTransport, Failure> {
    Ok(EitherTransport::Bluetooth(
        kenwood_thd75::BluetoothTransport::open(Some(peer))?,
    ))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn open(_peer: &str) -> Result<EitherTransport, Failure> {
    Err("Native Bluetooth reception requires Linux or macOS.".into())
}

/// Pass the sound of the radio to `send` for this time.
///
/// # Errors
///
/// Returns an error if the modem is not ready to receive at the start or at the
/// end, if the link breaks, or if `send` fails.
async fn listen(
    gateway: &mut DstarGateway<EitherTransport, PersistentMmdvm>,
    duration: Duration,
    mut send: impl FnMut(Audio) -> Result<(), Failure>,
) -> Result<Receiver, Failure> {
    // The first answer can still show the mode before the start.
    let _initial = gateway.poll_status().await?;
    let status = gateway.poll_status().await?;
    if status.mode != ModemMode::Dstar || status.flags.tx() {
        return Err("Expected D-STAR mode with transmit idle.".into());
    }
    aeprintln!("{LISTENING}");
    let mut receiver = Receiver::default();
    let end = tokio::time::Instant::now() + duration;
    while tokio::time::Instant::now() < end {
        let Ok(event) = tokio::time::timeout_at(end, gateway.next_event()).await else {
            break;
        };
        if let Some(frame) = event?.as_ref().and_then(|event| receiver.consume(event)) {
            send(frame)?;
        }
    }
    let status = gateway.poll_status().await?;
    if status.mode != ModemMode::Dstar || status.flags.tx() {
        return Err("The radio left receive mode. Check its status.".into());
    }
    Ok(receiver)
}

/// Listen to a radio in Reflector Terminal Mode, and close its connection.
///
/// A radio that answers the CAT command `ID` within 2 seconds is not in this
/// mode. The connection is closed in every case, and the mode stays on.
async fn receive(
    transport: EitherTransport,
    duration: Duration,
    send: impl FnMut(Audio) -> Result<(), Failure>,
) -> Result<Receiver, Failure> {
    let mut radio = Radio::new(transport);
    radio.set_timeout(Duration::from_secs(2));
    match radio.identify().await {
        Err(Error::Timeout(_)) => {}
        Ok(_) => {
            radio.disconnect().await?;
            return Err("CAT is active. Select Reflector Terminal on Bluetooth first.".into());
        }
        Err(error) => return Err(error.into()),
    }
    if radio.probe_silent_link().await != LinkDiagnosis::MmdvmMode {
        radio.disconnect().await?;
        return Err("No modem reply. Check menus 650 and 985.".into());
    }
    let config = DstarModemConfig::new("N0CALL")?;
    let mut gateway = DstarGateway::start_gateway_mode(radio, config)
        .await
        .map_err(|failure| failure.1)?;
    let received = listen(&mut gateway, duration, send).await;
    let (radio, summary) = gateway.stop().await?.into_parts();
    radio.disconnect().await?;
    if summary.dropped_frames() != Some(0) {
        return Err("Modem shutdown could not confirm a complete drain.".into());
    }
    received
}

/// Where the speech comes from.
pub(super) enum Source {
    /// What is spoken into a paired radio.
    Bluetooth { peer: String, duration: Duration },
    /// The calls on a module of a reflector.
    Reflector(Reflector),
    /// One call in a file.
    Recording(PathBuf),
}

/// Read a number of seconds from 1 through 65535.
fn duration(seconds: &str) -> Result<Duration, Failure> {
    let seconds = seconds
        .parse::<NonZeroU16>()
        .map_err(|_| "Use a duration from 1 through 65535 seconds.")?;
    Ok(Duration::from_secs(seconds.get().into()))
}

impl Source {
    fn parse(args: &[String]) -> Result<Self, Failure> {
        match args {
            [flag, peer, seconds] if flag == "--dstar-bt" && !peer.trim().is_empty() => {
                Ok(Self::Bluetooth {
                    peer: peer.clone(),
                    duration: duration(seconds)?,
                })
            }
            [flag, peer, user, module, seconds] if flag == "--dstar-ref" => Ok(Self::Reflector(
                Reflector::new(peer, user, module, duration(seconds)?)?,
            )),
            [flag, path] if flag == "--dstar-file" && !path.trim().is_empty() => {
                Ok(Self::Recording(path.into()))
            }
            [flag, ..] if flag == "--dstar-ref" => {
                Err("Use --dstar-ref HOST:PORT CALLSIGN MODULE SECONDS.".into())
            }
            [flag, ..] if flag == "--dstar-file" => Err("Use --dstar-file PATH.".into()),
            _ => Err("Use --dstar-bt PEER SECONDS.".into()),
        }
    }
}

/// Play a recording: a header with a valid checksum, and at least one AMBE
/// frame.
///
/// # Errors
///
/// Returns an error for a wrong checksum, before there is any sound, and for a
/// last frame that is not complete, after the sound of the others.
fn playback(mut input: impl BufRead, mut output: impl Write) -> Result<Receiver, Failure> {
    let mut bytes = [0; ENCODED_LEN];
    input.read_exact(&mut bytes)?;
    let header = DstarHeader::decode(&bytes);
    if header.encode() != bytes {
        return Err("Invalid D-STAR header checksum.".into());
    }
    let mut receiver = Receiver::default();
    receiver.start(&header);
    loop {
        let mut frame = [0; 9];
        input.read_exact(&mut frame)?;
        output.write_all(&receiver.decode(&frame).ok_or("Missing voice header.")?)?;
        if input.fill_buf()?.is_empty() {
            output.flush()?;
            return Ok(receiver);
        }
    }
}

/// What the command line asks for.
pub(super) enum Request {
    /// Print the list of reflectors.
    Directory(controls::Directory),
    /// Play a source.
    Playback {
        source: Source,
        /// Take commands from stdin meanwhile.
        interactive: bool,
        /// List the last calls at the end.
        history: bool,
    },
}

impl Request {
    /// Whether the first argument selects a D-STAR mode.
    pub(super) fn is_named_by(args: &[String]) -> bool {
        matches!(
            args.first().map(String::as_str),
            Some("--dstar-bt" | "--dstar-ref" | "--dstar-file" | "--dstar-list")
        )
    }

    /// Check the arguments without any input or output.
    pub(super) fn parse(mut args: Vec<String>) -> Result<Self, Failure> {
        if args.first().is_some_and(|flag| flag == "--dstar-list") {
            return controls::Directory::parse(&args).map(Self::Directory);
        }
        let (interactive, history) = controls::options(&mut args);
        let source = Source::parse(&args)?;
        if interactive && !matches!(source, Source::Reflector(_)) {
            return Err("Use --controls with --dstar-ref.".into());
        }
        Ok(Self::Playback {
            source,
            interactive,
            history,
        })
    }

    /// Print the list, or play the source to its end.
    pub(super) fn run(self) -> Result<(), Failure> {
        match self {
            Self::Directory(directory) => directory.print(),
            Self::Playback {
                source,
                interactive,
                history,
            } => play(source, interactive, history),
        }
    }
}

/// Play a source. The sound goes to stdout, and everything else to stderr.
fn play(source: Source, interactive: bool, history: bool) -> Result<(), Failure> {
    if std::io::stdout().is_terminal() {
        return Err("Pipe output to a mono PCM player at 8000 hertz.".into());
    }
    if let Source::Recording(path) = source {
        let file = File::open(path)?;
        let report = playback(BufReader::new(file), std::io::stdout().lock())?;
        if history {
            controls::history(&report);
        }
        aeprintln!("{}", report.summary());
        return Ok(());
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let (tx, rx) = sync_channel::<Audio>(25);
    let writer = std::thread::Builder::new()
        .name("dstar-audio".into())
        .spawn(move || {
            let mut out = std::io::stdout().lock();
            for audio in rx {
                out.write_all(&audio)?;
                out.flush()?;
            }
            Ok::<_, std::io::Error>(())
        })?;
    let result = runtime.block_on(async {
        let send = |frame| {
            tx.try_send(frame)
                .map_err(|_| "Audio output stalled. Check the player.".into())
        };
        match source {
            Source::Bluetooth { peer, duration } => {
                #[cfg(target_os = "linux")]
                let link = open(&peer).await?;
                #[cfg(not(target_os = "linux"))]
                let link = open(&peer)?;
                let report = Box::pin(receive(link, duration, send)).await?;
                aeprintln!("{TERMINAL_ACTIVE}");
                Ok(report)
            }
            Source::Reflector(server) => Box::pin(server.listen(send, interactive)).await,
            Source::Recording(_) => unreachable!("recordings bypass live reception"),
        }
    });
    drop(tx);
    writer
        .join()
        .map_err(|_| "Audio writer stopped unexpectedly.")??;
    let report = result?;
    if history {
        controls::history(&report);
    }
    aeprintln!("{}", report.summary());
    Ok(())
}
