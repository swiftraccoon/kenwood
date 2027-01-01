//! Uses the connection to a radio for a long time and checks that nothing in
//! the radio has changed.
//!
//! ```text
//! cargo run -p kenwood-thd75 --example link_regression -- /dev/cu.usbmodem101 60
//! cargo run -p kenwood-thd75 --example link_regression -- \
//!   [--baseline FILE] [--rounds N] [--tune MHZ | --dv-mcp MHZ] PORT SECONDS [ADDRESS]
//! ```
//!
//! | Argument | Meaning |
//! | --- | --- |
//! | PORT | USB port. On Linux use the link below `/dev/serial/by-id/`: the number of a `ttyACM` port can change when the radio restarts USB |
//! | SECONDS | time per connection and round |
//! | ADDRESS | Bluetooth address of the paired radio, to test this connection too; Linux only |
//! | `--baseline` | a backup (`.bin` or `.d75`) that the memory must equal at the start |
//! | `--rounds` | 1 to 255; without it 1 |
//! | `--tune` | first tunes the selected VFO to this frequency and back |
//! | `--dv-mcp` | the same for Band B in DV mode, for example 223.040; it can write page 7 of the memory |
//!
//! Set the radio to manual beacon, TNC off and automatic reports off, leave
//! both bands idle, and charge the battery to two thirds or more.
//!
//! The program reads the complete memory over USB. In each round it reconnects
//! over USB, and over Bluetooth if ADDRESS is given, and reads the battery
//! level once a second. Then it reads the memory again. All 500,480 bytes must
//! be the same, and also identity, firmware, TNC, selected band, both VFOs and
//! the GPS settings. A difference prints the changed pages, the first changed
//! offset and the number of changed bytes. Each read of the memory restarts the
//! USB connection.
//!
//! The `CHECK` lines count the CAT commands, errors, timeouts, reconnects and
//! missed reports, and show the reply time of the battery command in
//! microseconds with its reconnects. On Linux they also show the memory and the
//! open files of this program.
//!
//! Only `--tune` and `--dv-mcp` change the radio. They need what
//! `Radio::direct_tune` needs. Save a backup first. After a failure the
//! frequency can remain changed; the journal of the tuning then holds the old
//! one.
//!
//! Ctrl-C ends the program: a read of the memory after the page, and `--tune`
//! or `--dv-mcp` after the way back. The lines of the counters still come.

use std::fmt;
use std::num::{NonZeroU8, NonZeroU16, NonZeroU32};
use std::time::Duration;

use aprs_station as _;
use ax25_codec as _;
use checked_newtype as _;
use cli_console::Signal;
use cli_console::signals::EndSignals;
use dstar_gateway_core as _;
use durable_file as _;
use kenwood_card as _;
use kenwood_schema as _;
use kenwood_transport::Transport;
use kiss_link as _;
use kiss_tnc as _;
use mmdvm as _;
use mmdvm_core as _;
use nmea_codec as _;
use proptest as _;
use serde_json as _;
use thiserror as _;
use tokio::time::{Instant, sleep_until};
use tokio_serial as _;
use tracing as _;

use kenwood_thd75::protocol::programming::TOTAL_SIZE;
use kenwood_thd75::radio::programming::McpStop;
use kenwood_thd75::recovery::{RecoveryJournal, RecoveryKind, RecoveryOutcome};
use kenwood_thd75::types::{
    Band, BandMode, BatteryLevel, BeaconMode, CatChannelRecord, FirmwareIdentity, Frequency,
    GpsSettings, NmeaSentences, SerialInformation, TncMode, TncState, TuningMode,
};
use kenwood_thd75::{EitherTransport, LinkHealth, MemoryImage, Radio, SerialTransport};

mod common;
use common::until_signal;

type Failure = Box<dyn std::error::Error + Send + Sync>;
type Driver = Radio<EitherTransport>;

#[derive(PartialEq, Eq)]
struct State {
    identity: SerialInformation,
    firmware: FirmwareIdentity,
    display: BandMode,
    selected: Band,
    tnc: TncState,
    gps: GpsSettings,
    sentences: NmeaSentences,
    a: (TuningMode, CatChannelRecord),
    b: (TuningMode, CatChannelRecord),
}

async fn band_state(
    radio: &mut Radio<impl Transport>,
    band: Band,
) -> Result<(TuningMode, CatChannelRecord), Failure> {
    let tuning = radio.get_tuning_mode(band).await?;
    let record = radio.get_frequency_full(band).await?;
    if record.receive_frequency != radio.get_frequency(band).await? {
        return Err(format!("Band {band} FQ and FO disagree").into());
    }
    Ok((tuning, record))
}

async fn state(radio: &mut Radio<impl Transport>) -> Result<State, Failure> {
    let info = radio.inspect_cat().await?;
    if !info.supports_menu_schema()
        || info.tnc.mode != TncMode::Off
        || radio.get_auto_info().await?
        || radio.get_beacon_mode().await? != BeaconMode::Manual
    {
        return Err("Use supported firmware, manual beaconing, TNC off and AI off.".into());
    }
    Ok(State {
        identity: info.identity,
        firmware: info.firmware,
        display: radio.get_band_mode().await?,
        selected: radio.get_band().await?,
        tnc: info.tnc,
        gps: radio.get_gps_settings().await?,
        sentences: radio.get_gps_sentences().await?,
        a: band_state(radio, Band::A).await?,
        b: band_state(radio, Band::B).await?,
    })
}

async fn check(radio: &mut Radio<impl Transport>, baseline: &State) -> Result<(), Failure> {
    if state(radio).await? != *baseline {
        return Err("Radio identity, firmware or operating state changed.".into());
    }
    Ok(())
}

async fn snapshot(
    radio: &mut Radio<impl Transport>,
    baseline: &State,
    signal: impl Future<Output = Signal>,
) -> Result<MemoryImage, Failure> {
    check(radio, baseline).await?;
    if !matches!(
        radio.get_battery_level().await?,
        BatteryLevel::Full | BatteryLevel::TwoThirds | BatteryLevel::Charging
    ) {
        return Err("Charge the battery before reading a full image.".into());
    }
    let stop = McpStop::default();
    radio.set_mcp_stop(stop.clone());
    let image = until_signal(&stop, signal, radio.read_memory_image()).await?;
    check(radio, baseline).await?;
    Ok(image)
}

fn compare(before: &MemoryImage, after: &MemoryImage) -> Result<(), Failure> {
    let changes = before.page_changes(after).collect::<Vec<_>>();
    if let Some(change) = changes.first() {
        let first = change.first_offset();
        let pages = changes
            .iter()
            .map(|c| c.page().as_raw())
            .collect::<Vec<_>>();
        let count: usize = changes.iter().map(|c| c.changed_bytes()).sum();
        return Err(format!(
            "{count} bytes changed, first at {first:#x}. Changed pages {pages:?}. Compare with a fresh backup."
        )
        .into());
    }
    Ok(())
}

/// Reply times, counted in buckets. The limits of the buckets grow by 1 µs at
/// first and then by at most 1 %.
struct Latency {
    buckets: Vec<(u64, u64)>,
    samples: u64,
    maximum: u64,
}

impl Default for Latency {
    fn default() -> Self {
        let buckets = std::iter::successors(Some(0_u64), |&us| us.checked_add((us / 100).max(1)))
            .chain([u64::MAX])
            .map(|us| (us, 0))
            .collect();
        Self {
            buckets,
            samples: 0,
            maximum: 0,
        }
    }
}

impl Latency {
    fn observe(&mut self, elapsed: Duration) {
        let micros = u64::try_from(elapsed.as_nanos().div_ceil(1000)).unwrap_or(u64::MAX);
        let index = self.buckets.partition_point(|&(limit, _)| limit < micros);
        if let Some((_, count)) = self.buckets.get_mut(index) {
            *count = count.saturating_add(1);
            self.samples = self.samples.saturating_add(1);
            self.maximum = self.maximum.max(micros);
        }
    }

    fn percentile(&self, percent: u8) -> Option<u64> {
        let mut rank = (u128::from(self.samples) * u128::from(percent)).div_ceil(100);
        if rank == 0 {
            return None;
        }
        for &(ceiling, count) in &self.buckets {
            rank = rank.saturating_sub(u128::from(count));
            if rank == 0 {
                return Some(ceiling.min(self.maximum));
            }
        }
        None
    }
}

impl fmt::Display for Latency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "samples={}", self.samples)?;
        if let (Some(median), Some(p95)) = (self.percentile(50), self.percentile(95)) {
            write!(f, " p50_us={median} p95_us={p95} max_us={}", self.maximum)?;
        }
        Ok(())
    }
}

#[cfg(any(target_os = "linux", test))]
fn resident_kib(status: &str) -> Option<u64> {
    let mut fields = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?
        .split_whitespace();
    let value = fields.next()?.parse().ok()?;
    (fields.next()? == "kB" && fields.next().is_none()).then_some(value)
}

#[derive(Clone, Copy)]
struct Resources {
    rss_kib: u64,
    fds: u64,
}

#[cfg(target_os = "linux")]
fn resources() -> Option<Resources> {
    read_resources(std::path::Path::new("/proc/self"))
}

#[cfg(any(target_os = "linux", test))]
fn read_resources(process: &std::path::Path) -> Option<Resources> {
    let rss_kib = resident_kib(&std::fs::read_to_string(process.join("status")).ok()?)?;
    // Listing the directory opens a file itself.
    let fds = std::fs::read_dir(process.join("fd"))
        .ok()?
        .try_fold(0_u64, |count, entry| entry.ok().map(|_| count + 1))?
        .checked_sub(1)?;
    Some(Resources { rss_kib, fds })
}

#[cfg(not(target_os = "linux"))]
const fn resources() -> Option<Resources> {
    None
}

#[derive(Default)]
struct Trend {
    first: Option<Resources>,
    last: Option<Resources>,
    peak_rss: u64,
    peak_fds: u64,
    samples: u64,
    missed: u64,
}

impl Trend {
    fn observe(&mut self, reading: Option<Resources>) {
        let Some(value) = reading else {
            self.missed = self.missed.saturating_add(1);
            return;
        };
        self.first = self.first.or(Some(value));
        self.last = Some(value);
        self.peak_rss = self.peak_rss.max(value.rss_kib);
        self.peak_fds = self.peak_fds.max(value.fds);
        self.samples = self.samples.saturating_add(1);
    }
}

impl fmt::Display for Trend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (Some(first), Some(last)) = (self.first, self.last) else {
            return f.write_str("resources=unavailable");
        };
        write!(
            f,
            "resource_samples={} missed={} rss_start_kib={} rss_end_kib={} rss_peak_kib={} rss_delta_kib={:+} fds_start={} fds_end={} fds_peak={} fds_delta={:+}",
            self.samples,
            self.missed,
            first.rss_kib,
            last.rss_kib,
            self.peak_rss,
            i128::from(last.rss_kib) - i128::from(first.rss_kib),
            first.fds,
            last.fds,
            self.peak_fds,
            i128::from(last.fds) - i128::from(first.fds)
        )
    }
}

#[derive(Default)]
struct Metrics {
    latency: Latency,
    trend: Trend,
    exchanges: u64,
    errors: u64,
    timeouts: u64,
    reconnects: u64,
    restored: u64,
    missed_notifications: u64,
}

impl Metrics {
    const fn record_health(&mut self, start: LinkHealth, end: LinkHealth) {
        self.exchanges = self
            .exchanges
            .saturating_add(end.exchanges.saturating_sub(start.exchanges));
        self.errors = self
            .errors
            .saturating_add(end.errors.saturating_sub(start.errors));
        self.timeouts = self
            .timeouts
            .saturating_add(end.timeouts.saturating_sub(start.timeouts));
        self.reconnects = self
            .reconnects
            .saturating_add(end.reconnects.saturating_sub(start.reconnects));
        self.restored = self
            .restored
            .saturating_add(end.restored.saturating_sub(start.restored));
        self.missed_notifications = self.missed_notifications.saturating_add(
            end.missed_notifications
                .saturating_sub(start.missed_notifications),
        );
    }
}

impl fmt::Display for Metrics {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} exchanges={} errors={} timeouts={} reconnects={} restored={} missed_notifications={} {}",
            self.latency,
            self.exchanges,
            self.errors,
            self.timeouts,
            self.reconnects,
            self.restored,
            self.missed_notifications,
            self.trend
        )
    }
}

async fn exercise(
    radio: &mut Radio<impl Transport>,
    baseline: &State,
    duration: Duration,
    label: &str,
    total: &mut Metrics,
    signal: impl Future<Output = Signal>,
) -> Result<(), Failure> {
    let mut leg = Metrics::default();
    let start = radio.link_health();
    let before = resources();
    leg.trend.observe(before);
    total.trend.observe(before);
    let result = tokio::select! {
        biased;
        signal = signal => Err(format!("the program was stopped (signal {signal})").into()),
        result = sample(radio, baseline, duration, label, &mut leg, total) => result,
    };
    let end = radio.link_health();
    let after = resources();
    for metrics in [&mut leg, total] {
        metrics.trend.observe(after);
        metrics.record_health(start, end);
    }
    println!("CHECK {label} {leg}");
    result
}

async fn sample(
    radio: &mut Radio<impl Transport>,
    baseline: &State,
    duration: Duration,
    label: &str,
    leg: &mut Metrics,
    total: &mut Metrics,
) -> Result<(), Failure> {
    check(radio, baseline).await?;
    radio.reconnect().await?;
    check(radio, baseline).await?;
    let start = radio.link_health();
    println!("CHECK {label} reconnected. Sampling battery once per second.");
    let deadline = Instant::now() + duration;
    loop {
        let sent = Instant::now();
        let next = sent + Duration::from_secs(1);
        let result = radio.get_battery_level_reconnecting().await;
        let elapsed = sent.elapsed();
        let usage = resources();
        for metrics in [&mut *leg, &mut *total] {
            metrics.latency.observe(elapsed);
            metrics.trend.observe(usage);
        }
        let _battery = result?;
        sleep_until(next.min(deadline)).await;
        if Instant::now() >= deadline {
            break;
        }
    }
    check(radio, baseline).await?;
    let end = radio.link_health();
    let recovered = end.restored.saturating_sub(start.restored);
    println!("CHECK {label} recovered_disconnects={recovered}");
    if end.reconnects != end.restored
        || end.timeouts != 0
        || end.errors != recovered
        || end.missed_notifications != 0
    {
        return Err("Unexpected CAT error or incomplete reconnect.".into());
    }
    Ok(())
}

fn usb(port: &str) -> Result<Driver, Failure> {
    let serial =
        SerialTransport::open_with_baud(port, NonZeroU32::new(9600).ok_or("invalid baud")?)?;
    if !serial.uses_usb_serial() {
        return Err("Select an enumerated TH-D75 USB serial interface.".into());
    }
    Ok(Radio::new(EitherTransport::Serial(serial)))
}

#[derive(Clone, Copy)]
enum Trial {
    Direct(Frequency),
    SavedMode(Frequency),
}

impl Trial {
    fn parse(flag: &str, target: &str) -> Result<Self, Failure> {
        let frequency = Frequency::from_mhz_str(target)?;
        match flag {
            "--tune" => Ok(Self::Direct(frequency)),
            "--dv-mcp" => Ok(Self::SavedMode(frequency)),
            _ => Err("Use --tune or --dv-mcp followed by a target in MHz.".into()),
        }
    }

    async fn round_trip(self, radio: &mut Driver, baseline: &State) -> Result<(), Failure> {
        let journal = RecoveryJournal::for_user(RecoveryKind::DirectTune)?;
        let receipt = match self {
            Self::Direct(target) => {
                radio
                    .direct_tune_journaled(baseline.selected, target, &journal)
                    .await?
            }
            Self::SavedMode(target) => radio.direct_tune_223_journaled(target, &journal).await?,
        };
        if receipt.original().receive_frequency == receipt.target() {
            return Err("Select a different target to exercise a frequency change.".into());
        }
        let reviewed = journal.summary()?.ok_or("Missing tuning journal.")?;
        if reviewed.identity != baseline.identity
            || reviewed.tune
                != Some((
                    receipt.band(),
                    receipt.original().receive_frequency,
                    receipt.target(),
                ))
        {
            return Err("Unexpected journal. Inspect the radio before recovery.".into());
        }
        radio.reconnect().await?;
        if journal.recover_if(radio, &reviewed).await? != RecoveryOutcome::Restored {
            return Err("The VFO changed before recovery.".into());
        }
        check(radio, baseline).await?;
        println!("CHECK USB journal restored the original VFO after reconnect.");
        Ok(())
    }
}

struct Options {
    reference: Option<MemoryImage>,
    rounds: NonZeroU8,
    trial: Option<Trial>,
    port: String,
    duration: Duration,
    peer: Option<String>,
}

fn options() -> Result<Options, Failure> {
    let mut args = std::env::args().skip(1).peekable();
    let reference = if args.next_if(|arg| arg == "--baseline").is_some() {
        let path = args.next().ok_or("Supply a backup after --baseline.")?;
        Some(MemoryImage::open(&path)?)
    } else {
        None
    };
    let rounds = if args.next_if(|arg| arg == "--rounds").is_some() {
        args.next()
            .ok_or("Supply rounds from 1 to 255.")?
            .parse::<NonZeroU8>()?
    } else {
        NonZeroU8::MIN
    };
    let trial = args
        .next_if(|arg| arg.starts_with("--"))
        .map(|flag| Trial::parse(&flag, &args.next().ok_or("Supply a target in MHz.")?))
        .transpose()?;
    let port = args
        .next()
        .ok_or("Supply the USB port and seconds per link.")?;
    let seconds = args
        .next()
        .ok_or("Supply seconds per link.")?
        .parse::<NonZeroU16>()?;
    let duration = Duration::from_secs(u64::from(seconds.get()));
    let peer = args.next();
    if args.next().is_some() || (peer.is_some() && !cfg!(target_os = "linux")) {
        return Err(
            "Use a USB port, seconds per link and an optional Linux Bluetooth address.".into(),
        );
    }
    Ok(Options {
        reference,
        rounds,
        trial,
        port,
        duration,
        peer,
    })
}

#[tokio::main]
async fn main() -> Result<(), Failure> {
    let settings = options()?;
    let mut total = Metrics::default();
    let mut closed = Trend::default();
    let result = run(settings, &mut total, &mut closed).await;
    if total.exchanges != 0 || total.reconnects != 0 {
        println!("CHECK aggregate {total}");
        println!("CHECK disconnected {closed}");
    }
    result?;
    println!("CHECK PASS identity, both bands and all {TOTAL_SIZE} bytes match.");
    Ok(())
}

async fn run(settings: Options, total: &mut Metrics, closed: &mut Trend) -> Result<(), Failure> {
    let Options {
        reference,
        rounds,
        trial,
        port,
        duration,
        peer,
    } = settings;
    #[cfg(target_os = "linux")]
    let address = peer.map(|s| s.parse()).transpose()?;
    #[cfg(not(target_os = "linux"))]
    drop(peer);
    closed.observe(resources());
    let mut signals = EndSignals::with_hangup()?;
    let mut initial = usb(&port)?;
    let baseline = state(&mut initial).await?;
    let before = snapshot(&mut initial, &baseline, signals.recv()).await?;
    if let Some(reference) = reference {
        if let Err(error) = compare(&reference, &before) {
            initial.disconnect().await?;
            return Err(error);
        }
        println!("CHECK original backup matches all {TOTAL_SIZE} bytes.");
    }
    if let Some(trial) = trial {
        // A signal waits until the radio has its old frequency again.
        trial.round_trip(&mut initial, &baseline).await?;
    }
    let mut current = initial;
    for round in 1..=rounds.get() {
        println!("CHECK round {round} of {rounds}");
        let signal = signals.recv();
        let result = exercise(&mut current, &baseline, duration, "USB", total, signal).await;
        current.disconnect().await?;
        closed.observe(resources());
        result?;
        #[cfg(target_os = "linux")]
        if let Some(address) = address.clone() {
            let mut bluetooth = Radio::new(EitherTransport::connect_rfcomm(address).await?);
            let (label, signal) = ("Bluetooth", signals.recv());
            let result = exercise(&mut bluetooth, &baseline, duration, label, total, signal).await;
            bluetooth.disconnect().await?;
            closed.observe(resources());
            result?;
        }
        current = usb(&port)?;
    }
    let after = snapshot(&mut current, &baseline, signals.recv()).await?;
    current.disconnect().await?;
    closed.observe(resources());
    compare(&before, &after)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kenwood_thd75::protocol::programming;
    use kenwood_transport::MockTransport;

    const SERIAL_NUMBER: [&[u8]; 2] = [b"AE\r", b"AE SYN00001,K01\r"];

    /// The radio answers all questions of [`state`], each time the same.
    fn expect_state(mock: &mut MockTransport) {
        let replies: [[&[u8]; 2]; 17] = [
            [b"ID\r", b"ID TH-D75\r"],
            [b"FV\r", b"FV 1.03.000\r"],
            SERIAL_NUMBER,
            [b"BT\r", b"BT 0\r"],
            [b"TN\r", b"TN 0,0\r"],
            [b"AI\r", b"AI 0\r"],
            [b"PT\r", b"PT 0\r"],
            [b"DL\r", b"DL 0\r"],
            [b"BC\r", b"BC 0\r"],
            [b"GP\r", b"GP 0,0\r"],
            [b"GS\r", b"GS 1,0,0,0,0,0\r"],
            [b"VM 0\r", b"VM 0,0\r"],
            [
                b"FO 0\r",
                b"FO 0,0146900000,0005000000,0,0,1,0,0,0,0,0,0,1,0,08,08,000,0,CQCQCQ,0,00\r",
            ],
            [b"FQ 0\r", b"FQ 0,0146900000\r"],
            [b"VM 1\r", b"VM 1,0\r"],
            [
                b"FO 1\r",
                b"FO 1,0145240000,0003000000,0,0,0,0,0,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00\r",
            ],
            [b"FQ 1\r", b"FQ 1,0145240000\r"],
        ];
        for [question, reply] in replies {
            mock.expect(question, reply);
        }
    }

    /// The radio is there again after the connection was closed.
    fn expect_reconnect(mock: &mut MockTransport) {
        let [question, reply] = SERIAL_NUMBER;
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(question, reply);
    }

    async fn interrupt_after(time: Duration) -> Signal {
        tokio::time::sleep(time).await;
        Signal::Interrupt
    }

    #[tokio::test(start_paused = true)]
    async fn a_signal_ends_the_read_of_the_memory_and_programming_mode() -> Result<(), Failure> {
        let mut mock = MockTransport::new();
        expect_state(&mut mock);
        expect_state(&mut mock);
        mock.expect(b"BL\r", b"BL 3\r");
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        mock.expect(&[programming::EXIT], &[programming::ACK]);
        expect_reconnect(&mut mock);
        let mut radio = Radio::new(mock);
        let baseline = state(&mut radio).await?;

        let signal = interrupt_after(Duration::from_millis(20));
        let Err(error) = snapshot(&mut radio, &baseline, signal).await else {
            return Err("the program did not stop".into());
        };
        assert!(
            error.to_string().contains("is not in programming mode"),
            "{error}"
        );
        assert!(!radio.cat_recovery_required(), "it answers commands");
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn after_a_signal_the_counters_so_far_remain() -> Result<(), Failure> {
        let mut mock = MockTransport::new();
        expect_state(&mut mock);
        expect_state(&mut mock);
        expect_reconnect(&mut mock);
        expect_state(&mut mock);
        for _ in 0..3 {
            mock.expect(b"BL\r", b"BL 3\r");
        }
        let mut radio = Radio::new(mock);
        let baseline = state(&mut radio).await?;

        let mut total = Metrics::default();
        let signal = interrupt_after(Duration::from_millis(2_500));
        let minute = Duration::from_secs(60);
        let result = exercise(&mut radio, &baseline, minute, "USB", &mut total, signal).await;
        let Err(error) = result else {
            return Err("the program did not stop".into());
        };
        assert_eq!(
            error.to_string(),
            "the program was stopped (signal interrupt)"
        );
        assert_eq!((total.latency.samples, total.reconnects), (3, 1), "{total}");
        Ok(())
    }

    #[test]
    fn bounded_histogram_reports_nearest_ranks_and_exact_rounded_maximum() -> Result<(), Failure> {
        let mut timing = Latency::default();
        let capacity = timing.buckets.capacity();
        assert_eq!(timing.to_string(), "samples=0", "invented an empty timing");
        for us in 1..=19 {
            timing.observe(Duration::from_micros(us));
        }
        timing.observe(Duration::from_nanos(20_000_000_001));
        assert_eq!(
            timing.to_string(),
            "samples=20 p50_us=10 p95_us=19 max_us=20000001",
            "a single slow recovery must remain visible"
        );
        for _ in 0..100_000 {
            timing.observe(Duration::from_micros(54_321));
        }
        let median = timing.percentile(50).ok_or("missing p50")?;
        assert!((54_321..=54_865).contains(&median), "p50={median}");
        assert_eq!(timing.buckets.capacity(), capacity, "unbounded growth");
        assert_eq!(timing.samples, 100_020, "lost samples");
        Ok(())
    }

    #[test]
    fn process_sample_ignores_peak_and_the_directory_reader() -> Result<(), Failure> {
        assert_eq!(resident_kib("VmRSS: 2 MB"), None, "wrong unit");
        assert_eq!(resident_kib("VmRSS: -2 kB"), None, "negative memory");
        let root = std::env::temp_dir().join(format!("thd75-proc-{}", std::process::id()));
        std::fs::create_dir(&root)?;
        let fd = root.join("fd");
        std::fs::create_dir(&fd)?;
        std::fs::write(root.join("status"), "VmHWM:\t900 kB\nVmRSS:\t  700 kB\n")?;
        assert!(read_resources(&root).is_none(), "no iterator descriptor");
        std::fs::write(fd.join("0"), [])?;
        std::fs::write(fd.join("1"), [])?;
        std::fs::write(fd.join("2"), [])?;
        let sample = read_resources(&root);
        std::fs::remove_dir_all(&root)?;
        let sample = sample.ok_or("missing procfs sample")?;
        assert_eq!(sample.rss_kib, 700, "reported high-water mark");
        assert_eq!(sample.fds, 2, "included the sample's own descriptor");
        Ok(())
    }

    #[test]
    fn process_trend_preserves_baseline_and_signed_changes_across_gaps() {
        let mut trend = Trend::default();
        trend.observe(None);
        assert_eq!(
            trend.to_string(),
            "resources=unavailable",
            "invented zeroes"
        );
        trend.observe(Some(Resources {
            rss_kib: 500,
            fds: 7,
        }));
        trend.observe(Some(Resources {
            rss_kib: 900,
            fds: 11,
        }));
        trend.observe(None);
        trend.observe(Some(Resources {
            rss_kib: 680,
            fds: 5,
        }));
        let report = trend.to_string();
        assert!(report.contains("resource_samples=3 missed=2"), "{report}");
        assert!(
            report
                .contains("rss_start_kib=500 rss_end_kib=680 rss_peak_kib=900 rss_delta_kib=+180"),
            "{report}"
        );
        assert!(
            report.contains("fds_start=7 fds_end=5 fds_peak=11 fds_delta=-2"),
            "{report}"
        );
    }

    #[test]
    fn aggregate_health_excludes_image_reads_and_counts_failed_reconnects() {
        let mut total = Metrics::default();
        let initial = LinkHealth {
            exchanges: 40,
            reconnects: 1,
            restored: 1,
            ..LinkHealth::default()
        };
        let first = LinkHealth {
            exchanges: 60,
            reconnects: 2,
            restored: 2,
            ..initial
        };
        let second = LinkHealth {
            exchanges: 7,
            errors: 2,
            timeouts: 1,
            reconnects: 2,
            restored: 1,
            missed_notifications: 4,
            ..LinkHealth::default()
        };
        total.record_health(initial, first);
        total.record_health(LinkHealth::default(), second);
        let report = total.to_string();
        assert!(
            report.contains(
                "exchanges=27 errors=2 timeouts=1 reconnects=3 restored=2 missed_notifications=4"
            ),
            "{report}"
        );
    }

    #[test]
    fn saved_mode_is_explicit() -> Result<(), Failure> {
        assert!(
            matches!(Trial::parse("--tune", "223.040")?, Trial::Direct(_)),
            "implicit MCP"
        );
        assert!(
            matches!(Trial::parse("--dv-mcp", "223.040")?, Trial::SavedMode(f) if f.as_hz() == 223_040_000),
            "lost saved-mode selection"
        );
        assert!(Trial::parse("--dv", "223.040").is_err(), "ambiguous mode");
        assert!(Trial::parse("--tune", "1e5").is_err(), "nondecimal MHz");
        Ok(())
    }

    #[test]
    fn reject_short_pairs_and_hidden_mode_changes() -> Result<(), Failure> {
        assert!(
            MemoryImage::from_raw(Vec::new()).is_err(),
            "empty image is incomplete"
        );
        let original = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
        compare(&original, &original)?;
        let mut multiple = original.clone();
        multiple.write_region(0x700, &[1])?;
        multiple.write_region(0x749, &[4])?;
        multiple.write_region(0x800, &[2])?;
        let report = compare(&original, &multiple)
            .err()
            .ok_or("missed drift")?
            .to_string();
        assert!(
            report.contains("3 bytes changed, first at 0x700. Changed pages [7, 8]"),
            "{report}"
        );
        for index in [0x639, 0x739, 0x749, TOTAL_SIZE - 1] {
            let mut after = original.clone();
            after.write_region(index, &[1])?;
            assert!(compare(&original, &after).is_err(), "missed {index:#x}");
        }
        Ok(())
    }
}
