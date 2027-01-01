//! A received call that begins at any moment around the data.
//!
//! The radio here does what firmware 1.02 and 1.03 did with such data in an
//! emulator, with a time from the middle of what was measured there.

use std::collections::BTreeSet;
use std::sync::MutexGuard;

use super::*;
use crate::radio::fixture::{Model, Modeled, Wire};

/// The radio shows a call this long after its beginning and after its end.
const SHOWS_AFTER: Duration = Duration::from_millis(25);
const SHOWS_FOR: Duration = Duration::from_millis(60);
/// The radio keeps data when a call begins within this time after it, or has
/// begun this long before.
const KEEPS_BEFORE: Duration = Duration::from_millis(490);
const KEEPS_AFTER: Duration = Duration::from_millis(14);
/// Data blocks the radio when a call has begun this long before it at most.
const BLOCKS_UNTIL: Duration = Duration::from_millis(54);
/// The radio refuses changes from this time after the data.
const COLLECTS_AFTER: Duration = Duration::from_millis(70);
/// A call ends that this long after its beginning.
const FREES_AFTER: Duration = Duration::from_millis(20);

/// The lengths of a call with 14 bytes and of one with 450.
const SHORT: Duration = Duration::from_millis(217);
const LONG: Duration = Duration::from_millis(1_177);

/// What becomes of data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Fate {
    GoesOut,
    IsKept,
    Blocks,
    IsDropped,
}

/// A radio in data mode. Band A is in DV and receives calls. Band B is in FM
/// and was tuned away from its channel.
struct Machine {
    /// When each call begins and ends.
    calls: Vec<(Instant, Instant)>,
    /// From when until when the radio refuses changes for data.
    refuses: Option<(Instant, Instant)>,
    /// When data has blocked it.
    blocked: Option<Instant>,
    /// The end of a call that it receives without showing it.
    hides_until: Option<Instant>,
    /// It keeps all data, because a squelch level came just as a call ended.
    is_stuck: bool,
    /// What it would send in front of the next data.
    kept: Vec<u8>,
    /// What has gone out, one entry for each call.
    sent: Vec<Vec<u8>>,
    fates: BTreeSet<Fate>,
    /// It got an `RX` while it was blocked.
    is_silent: bool,
    roles: String,
    display: String,
    tuned: String,
}

impl Machine {
    fn new(calls: Vec<(Instant, Instant)>, display: &str) -> Self {
        Self {
            calls,
            refuses: None,
            blocked: None,
            hides_until: None,
            is_stuck: false,
            kept: Vec::new(),
            sent: Vec::new(),
            fates: BTreeSet::new(),
            is_silent: false,
            roles: "BC 0,0".to_owned(),
            display: display.to_owned(),
            tuned: TUNED.1.trim_end().to_owned(),
        }
    }

    /// Carry out what has happened until now.
    fn catch_up(&mut self) {
        let now = Instant::now();
        let Some(since) = self.blocked else { return };
        let next = self.calls.iter().find(|(begin, _)| *begin > since);
        if let Some((begin, end)) = next
            && now >= *begin + FREES_AFTER
        {
            self.blocked = None;
            self.hides_until = Some(*end);
        }
    }

    /// The call that the band receives now, as far as the radio shows it. It
    /// hears none while it transmits.
    fn shows_a_call(&self) -> bool {
        let now = Instant::now();
        let deaf_until = self.refuses.map(|(_, until)| until);
        self.calls.iter().any(|(begin, end)| {
            let heard = deaf_until.map_or(*begin, |until| until.max(*begin));
            heard + SHOWS_AFTER <= now && now < *end + SHOWS_FOR && self.hides_until != Some(*end)
        })
    }

    fn refuses_changes(&self) -> bool {
        let now = Instant::now();
        let is_blocked = self
            .blocked
            .is_some_and(|since| now >= since + COLLECTS_AFTER);
        is_blocked
            || self
                .refuses
                .is_some_and(|(from, until)| from <= now && now < until)
    }

    fn take_data(&mut self, data: &[u8]) {
        self.catch_up();
        let now = Instant::now();
        let fate = self.fate(data);
        let _is_new = self.fates.insert(fate);
        match fate {
            Fate::GoesOut => {
                let length = u32::try_from(data.len()).unwrap_or(u32::MAX);
                let time = Duration::from_millis(735) + Duration::from_micros(2_240) * length;
                self.refuses = Some((now + COLLECTS_AFTER, now + time));
                self.sent
                    .push([mem::take(&mut self.kept), data.to_vec()].concat());
            }
            Fate::IsKept => self.kept.extend(data),
            Fate::Blocks => self.blocked = Some(now),
            Fate::IsDropped => {}
        }
    }

    fn fate(&mut self, data: &[u8]) -> Fate {
        let now = Instant::now();
        assert_eq!(self.roles, "BC 0,0", "{data:?} goes out on another band");
        if self.blocked.is_some() || self.refuses_changes() {
            return Fate::IsDropped;
        }
        if self.is_stuck {
            return Fate::IsKept;
        }
        let is_near = |(begin, end): &&(Instant, Instant)| {
            *begin < now + KEEPS_BEFORE && now < *end + SHOWS_FOR
        };
        let Some((begin, end)) = self.calls.iter().find(is_near).copied() else {
            return Fate::GoesOut;
        };
        if self.hides_until == Some(end) {
            return Fate::IsDropped;
        }
        let age = now.saturating_duration_since(begin);
        if age <= KEEPS_AFTER {
            self.hides_until = Some(end);
            self.refuses = Some((now + COLLECTS_AFTER, begin + FREES_AFTER));
            Fate::IsKept
        } else if age <= BLOCKS_UNTIL {
            Fate::Blocks
        } else {
            Fate::IsDropped
        }
    }
}

impl Model for Machine {
    fn answer(&mut self, line: &str) -> Option<String> {
        self.catch_up();
        self.is_silent |= line == "RX" && self.blocked.is_some();
        if self.is_silent {
            return None;
        }
        let known = [RESTS[0], CLOSED, TN, PT, ID, DROPS_KEPT[0]];
        let known = [&CHECKED[..], &known].concat();
        let known = known.iter().find(|(command, _)| *command == line);
        let hides_band_b = self.display == "DL 1";
        let answer: &str = match (line, known) {
            (_, Some((_, answer))) => answer.trim_end(),
            ("FV", _) => "FV 1.03",
            ("TY", _) => "TY K,2,1",
            ("BC", _) => &self.roles,
            ("DL", _) => &self.display,
            ("FQ 1", _) => &self.tuned,
            ("BY 0", _) if self.shows_a_call() => BUSY.1.trim_end(),
            ("BY 0", _) => FREE.1.trim_end(),
            ("VD", _) => "VD 4",
            ("RX", _) => "RX",
            ("VM 1,1" | "FQ 1,0439500000", _) if hides_band_b => "N",
            _ if self.refuses_changes() => "N",
            _ => line,
        };
        let answer = answer.to_owned();
        if answer == line {
            match line.split_at_checked(3) {
                Some(("BC ", _)) => line.clone_into(&mut self.roles),
                Some(("DL ", _)) => line.clone_into(&mut self.display),
                Some(("FQ ", _)) => line.clone_into(&mut self.tuned),
                Some(("SQ ", _)) => self.is_stuck = false,
                Some(("VM ", _)) => {
                    self.kept.clear();
                    "FQ 1,0438800000".clone_into(&mut self.tuned);
                }
                _ => {}
            }
        }
        Some(answer)
    }
}

/// The radio, which outlives its connections.
struct Air(Modeled<Machine>);

impl Air {
    /// Band A receives calls that begin this long after now.
    fn with_calls(calls: &[(Duration, Duration)], display: &str) -> Self {
        let now = Instant::now();
        let calls = calls
            .iter()
            .map(|(begin, length)| (now + *begin, now + *begin + *length));
        Self(Modeled::new(Machine::new(calls.collect(), display)))
    }

    fn machine(&self) -> MutexGuard<'_, Machine> {
        self.0.lock()
    }

    /// A session with it, on a connection for the data and one for commands.
    async fn session(&self) -> Result<DataSession<Wire<Machine>>, Error> {
        let mut radio = Radio::new(self.0.connect());
        let _identity = radio.identify().await?;
        let data = self.0.connect_for(Machine::take_data);
        Ok(DataSession::new(data, radio))
    }
}

/// Check what every ending has to leave: a radio that answers, with its bands
/// as they were.
fn assert_left_as_before(machine: &Machine, display: &str, case: &str) {
    assert!(!machine.is_silent, "{case}: an RX has silenced the radio");
    assert_eq!(machine.display, display, "{case}");
    assert_eq!(machine.roles, "BC 0,0", "{case}");
    assert_eq!(machine.tuned, TUNED.1.trim_end(), "{case}");
}

/// The data goes out once, or the error says that it did not.
#[tokio::test(start_paused = true)]
async fn data_goes_out_once_whenever_a_call_begins() -> TestResult {
    let mut fates = BTreeSet::<Fate>::new();
    let ends = [&[][..], &[SHORT], &[LONG]];
    for begins in (0..1_200).step_by(3) {
        let begins = Duration::from_millis(begins);
        for (length, others, display) in [
            (SHORT, ends[0], "DL 0"),
            (LONG, ends[0], "DL 1"),
            (SHORT, ends[1], "DL 1"),
            (LONG, ends[2], "DL 0"),
        ] {
            let case = format!("{length:?} after {begins:?}, then {others:?}");
            // Another call begins three seconds later.
            let later = begins + Duration::from_secs(3);
            let mut calls = vec![(begins, length)];
            calls.extend(others.iter().map(|length| (later, *length)));
            let air = Air::with_calls(&calls, display);
            let mut session = air.session().await?;
            let sent = session.send(Band::A, b"Hello").await;
            let finished = session.finish().await;
            let machine = air.machine();
            fates.extend(&machine.fates);
            assert_left_as_before(&machine, display, &case);
            if is_blocked_error(&sent) {
                assert!(others.is_empty(), "{case}: the next call frees it");
                assert!(is_blocked_error(&finished), "{case}: {finished:?}");
                assert!(machine.blocked.is_some(), "{case}: it is not blocked");
                assert!(machine.sent.is_empty(), "{case}: {:?}", machine.sent);
            } else {
                sent.map_err(|error| format!("{case}: {error}"))?;
                finished.map_err(|error| format!("{case}: {error}"))?;
                assert_eq!(machine.sent, [b"Hello"], "{case}");
            }
        }
    }
    let all = [Fate::GoesOut, Fate::IsKept, Fate::Blocks, Fate::IsDropped];
    assert!(fates.iter().eq(&all), "only {fates:?} was tried");
    Ok(())
}

/// Somebody has closed an open squelch, or has set one just as a call ended.
#[tokio::test(start_paused = true)]
async fn data_goes_out_once_after_a_change_of_the_squelch() -> TestResult {
    for display in ["DL 0", "DL 1"] {
        let air = Air::with_calls(&[], display);
        air.machine().is_stuck = true;
        let mut session = air.session().await?;
        session.send(Band::A, b"Hello").await?;
        session.finish().await?;
        let machine = air.machine();
        assert_eq!(machine.sent, [b"Hello"], "{display}");
        assert_left_as_before(&machine, display, display);
    }
    Ok(())
}

/// The program is stopped at any moment, and sends something else.
#[tokio::test(start_paused = true)]
async fn a_dropped_send_leaves_nothing_behind() -> TestResult {
    let mut fates = BTreeSet::<Fate>::new();
    // The first data goes out after about 480 ms.
    for begins in (440..640).step_by(11) {
        for dropped in (0..1_400).step_by(29) {
            let case = format!("a call after {begins} ms, dropped after {dropped} ms");
            let calls = [
                (Duration::from_millis(begins), SHORT),
                (Duration::from_secs(4), SHORT),
            ];
            let air = Air::with_calls(&calls, "DL 1");
            let mut session = air.session().await?;
            let first = session.send(Band::A, b"first");
            let first = timeout(Duration::from_millis(dropped), first).await;
            let next = session.send(Band::A, b"next").await;
            next.map_err(|error| format!("{case}: {error}"))?;
            let finished = session.finish().await;
            finished.map_err(|error| format!("{case}: {error}"))?;
            let machine = air.machine();
            fates.extend(&machine.fates);
            assert_left_as_before(&machine, "DL 1", &case);
            let sent = machine.sent.clone();
            drop(machine);
            // The data of a dropped future can have gone out as well.
            let (next, firsts) = sent.split_last().ok_or("nothing went out")?;
            assert_eq!(next, b"next", "{case}");
            assert!(
                firsts.iter().all(|sent| sent == b"first"),
                "{case}: {firsts:?}"
            );
            assert!(firsts.len() < 2, "{case}: it went out twice");
            assert!(first.is_err() || firsts.len() == 1, "{case}: {first:?}");
        }
    }
    assert!(fates.contains(&Fate::Blocks), "only {fates:?} was tried");
    Ok(())
}
