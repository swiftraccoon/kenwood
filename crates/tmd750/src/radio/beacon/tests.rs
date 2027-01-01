//! A beacon that goes out at any moment after the command, and the changes that
//! wait for it.
//!
//! The radio here loses the beacon, and more, when a change comes before that.
//! It did so with firmware 1.02 and 1.03 in an emulator, at some moments.

use tokio::time::timeout;

use super::*;
use crate::error::ProtocolError;
use crate::radio::ToPutBack;
use crate::radio::fixture::{Model, Modeled, Wire};
use crate::types::{Band, BandDisplay, SelectableTncMode, SquelchLevel};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const MS: Duration = Duration::from_millis(1);

/// What goes on the air: how long after the `BE`, for how long, and where.
#[derive(Debug, Clone, Copy)]
struct OnAir {
    begins: Duration,
    lasts: Duration,
    band: Band,
}

/// A radio in APRS mode on band A, with the beacon method Manual.
#[derive(Debug, Clone, Default)]
struct Machine {
    on_air: Vec<OnAir>,
    /// How long band A receives something after the `BE`.
    is_busy_for: Duration,
    /// It is in DV Gateway Mode, with band A as the control band.
    refuses_squelch: bool,
    /// When it got the `BE`.
    asked: Option<Instant>,
    /// Each change that it has taken, and how long after the `BE` if there was one.
    changes: Vec<(String, Option<Duration>)>,
}

impl Machine {
    /// A radio that sends a beacon this long after the `BE`.
    fn that_sends(begins: Duration, lasts: Duration) -> Self {
        Self {
            on_air: vec![OnAir {
                begins,
                lasts,
                band: Band::A,
            }],
            ..Self::default()
        }
    }

    /// How long ago the `BE` was.
    fn since(&self) -> Option<Duration> {
        self.asked.map(|asked| asked.elapsed())
    }

    /// What it transmits now.
    fn sends(&self) -> Option<OnAir> {
        let since = self.since()?;
        let is_now = |sent: &&OnAir| (sent.begins..sent.begins + sent.lasts).contains(&since);
        self.on_air.iter().find(is_now).copied()
    }

    /// When the last transmission is over, after the `BE`.
    fn is_over_after(&self) -> Duration {
        let ends = self.on_air.iter().map(|sent| sent.begins + sent.lasts);
        ends.max().unwrap_or_default()
    }

    /// The first change that came after the `BE` and before everything was over.
    fn too_early(&self) -> Option<&(String, Option<Duration>)> {
        let end = self.is_over_after();
        let is_early = |since: Option<Duration>| since.is_some_and(|since| since < end);
        self.changes.iter().find(|(_, since)| is_early(*since))
    }

    /// The bands that it names: the last ones that it has got, or the band on which
    /// it transmits as PTT band.
    fn roles(&self) -> &str {
        match self.sends().map(|sent| sent.band) {
            Some(Band::A) => return "BC 0,0",
            Some(Band::B) => return "BC 0,1",
            None => {}
        }
        let given = self.changes.iter().rev().map(|(change, _)| change);
        let mut given = given.filter(|change| change.starts_with("BC "));
        given.next().map_or("BC 0,0", String::as_str)
    }
}

impl Model for Machine {
    fn answer(&mut self, line: &str) -> Option<String> {
        let sends = self.sends();
        let is_busy = self.since().is_some_and(|since| since < self.is_busy_for);
        let answer = match line {
            "ID" => "ID TM-D750",
            "FV" => "FV 1.03",
            "TY" => "TY K,2,1",
            "PT" => "PT 0",
            "TN" => "TN 1,0",
            "GW" => "GW 0",
            "DL" => "DL 0",
            "FQ 0" => "FQ 0,0145000000",
            "VD" => "VD 1",
            "SQ 0" => "SQ 0,7",
            "BY 0" if is_busy || sends.is_some() => "BY 0,1",
            "BY 0" => "BY 0,0",
            "BY 1" => "BY 1,0",
            "BC" => self.roles(),
            _ if sends.is_some() => "N",
            "SQ 0,7" if self.refuses_squelch => "N",
            "SQ 0,7" | "VD 1" => line,
            "BE" => {
                self.asked = Some(Instant::now());
                line
            }
            _ => {
                self.changes.push((line.to_owned(), self.since()));
                line
            }
        };
        Some(answer.to_owned())
    }
}

/// The radio, and a connection to it.
async fn connected(machine: Machine) -> Result<(Modeled<Machine>, Radio<Wire<Machine>>), Error> {
    let modeled = Modeled::new(machine);
    let mut radio = Radio::new(modeled.connect());
    let _identity = radio.identify().await?;
    Ok((modeled, radio))
}

/// The call for a beacon returns when it is over, whenever it begins.
#[tokio::test(start_paused = true)]
async fn a_beacon_is_over_when_the_call_returns() -> TestResult {
    for begins in (0..2_900).step_by(13) {
        for lasts in [100, 620, 3_000] {
            let (begins, lasts) = (begins * MS, lasts * MS);
            let (modeled, mut radio) = connected(Machine::that_sends(begins, lasts)).await?;
            radio.send_aprs_beacon().await?;
            let since = modeled.lock().since().ok_or("no BE")?;
            let end = begins + lasts;
            let soon = end..end + 200 * MS;
            assert!(soon.contains(&since), "{begins:?} {lasts:?}: {since:?}");
        }
    }
    Ok(())
}

/// Whoever has dropped the call: no change goes out before the beacon is over.
#[tokio::test(start_paused = true)]
async fn a_change_waits_for_a_beacon_whose_call_was_dropped() -> TestResult {
    let lasts = 300 * MS;
    let mut has_waited = 0;
    for begins in [0, 40, 110, 600, 2_000] {
        for dropped in (0..3_000).step_by(37) {
            let machine = Machine::that_sends(begins * MS, lasts);
            let (modeled, mut radio) = connected(machine).await?;
            let sent = timeout(dropped * MS, radio.send_aprs_beacon()).await;
            let case = format!("begins after {begins} ms, dropped after {dropped} ms");
            radio.set_beacon_method(BeaconMethod::Manual).await?;
            let machine = modeled.lock();
            assert_eq!(machine.too_early(), None, "{case}");
            assert_eq!(machine.changes.len(), 1, "{case}: {:?}", machine.changes);
            has_waited += u32::from(sent.is_err() && machine.asked.is_some());
        }
    }
    assert!(has_waited > 50, "only {has_waited} calls were dropped");
    Ok(())
}

/// Everything that can meet the beginning of a beacon waits for it, also what
/// does not go through [`Radio::command`]. A reading does not.
#[tokio::test(start_paused = true)]
async fn all_that_changes_the_bands_waits_for_a_beacon() -> TestResult {
    type Act = fn(&mut Radio<Wire<Machine>>) -> Acted<'_>;
    type Acted<'a> = std::pin::Pin<Box<dyn Future<Output = Result<(), Error>> + 'a>>;
    let acts: [(&str, Act); 5] = [
        ("DL 1", |radio| {
            Box::pin(radio.set_band_display(BandDisplay::Single))
        }),
        ("TN 0,0", |radio| {
            Box::pin(radio.set_tnc_mode(SelectableTncMode::Off, Band::A))
        }),
        ("TX", |radio| {
            Box::pin(radio.transmit_for(Band::A, 100 * MS))
        }),
        ("0M PROGRAM", |radio| {
            Box::pin(async {
                let _session = radio.enter_mcp().await?;
                Ok(())
            })
        }),
        ("", |radio| Box::pin(radio.finish())),
    ];
    for (line, act) in acts {
        let machine = Machine::that_sends(1_000 * MS, 300 * MS);
        let (modeled, mut radio) = connected(machine).await?;
        let sent = timeout(200 * MS, radio.send_aprs_beacon()).await;
        assert!(sent.is_err(), "{line}: {sent:?}");

        let read = Instant::now();
        let _level = radio.get_squelch(Band::A).await?;
        assert!(read.elapsed() < 50 * MS, "{line}: a reading has waited");

        // The radio here does not answer all that follows, which is not what is
        // looked at.
        let acted = act(&mut radio).await;
        let machine = modeled.lock().clone();
        assert_eq!(machine.too_early(), None, "{line}: {acted:?}");
        let has_come = machine.changes.iter().any(|(change, _)| change == line);
        assert!(line.is_empty() || has_come, "{line}: {acted:?}");
        let since = machine.since().ok_or("no BE")?;
        assert!(since >= machine.is_over_after(), "{line}: {since:?}");
    }
    Ok(())
}

/// A radio can refuse to take its control band back right before the beacon. It
/// gets that after the beacon, and a reading does not wait for it.
#[tokio::test(start_paused = true)]
async fn the_control_band_goes_back_after_a_beacon() -> TestResult {
    let machine = Machine {
        changes: vec![("BC 1,1".to_owned(), None)],
        ..Machine::that_sends(1_000 * MS, 300 * MS)
    };
    let (modeled, mut radio) = connected(machine).await?;
    let _roles = radio.take_bands_for_tx(Band::B).await?;
    let lent = std::mem::replace(&mut radio.to_put_back, ToPutBack::NOTHING);
    let sent = timeout(200 * MS, radio.send_aprs_beacon()).await;
    assert!(sent.is_err(), "{sent:?}");
    radio.to_put_back = lent;

    let read = Instant::now();
    let _level = radio.get_squelch(Band::A).await?;
    assert!(read.elapsed() < 50 * MS, "a reading has waited");

    radio.set_beacon_method(BeaconMethod::Manual).await?;
    let _level = radio.get_squelch(Band::A).await?;
    let machine = modeled.lock().clone();
    assert_eq!(machine.too_early(), None);
    let last = machine.changes.last().map(|(change, _)| change.as_str());
    assert_eq!(last, Some("BC 1,1"), "{:?}", machine.changes);
    Ok(())
}

/// Without a callsign, for example, the radio takes the command and sends
/// nothing.
#[tokio::test(start_paused = true)]
async fn a_beacon_that_never_goes_out_is_an_error() -> TestResult {
    let (modeled, mut radio) = connected(Machine::default()).await?;
    let not_sent = radio.send_aprs_beacon().await;
    assert!(
        matches!(not_sent, Err(Error::BeaconNotSent)),
        "{not_sent:?}"
    );
    let since = modeled.lock().since().ok_or("no BE")?;
    let limits = SENT_WITHIN..SENT_WITHIN + Duration::from_secs(1);
    assert!(limits.contains(&since), "given up after {since:?}");
    let started = Instant::now();
    radio.set_beacon_method(BeaconMethod::Manual).await?;
    assert!(started.elapsed() < 100 * MS, "waited again");
    Ok(())
}

/// The radio sends the beacon when the band is free, however long that takes.
#[tokio::test(start_paused = true)]
async fn a_beacon_that_waits_for_the_band_is_an_error_until_it_is_out() -> TestResult {
    let machine = Machine {
        is_busy_for: Duration::from_secs(70),
        ..Machine::that_sends(Duration::from_secs(71), 300 * MS)
    };
    let (modeled, mut radio) = connected(machine).await?;
    let waits = radio.send_aprs_beacon().await;
    let is_waiting =
        |waits: &Result<(), Error>| matches!(waits, Err(Error::BeaconWaits { band: Band::A }));
    assert!(is_waiting(&waits), "{waits:?}");
    let since = modeled.lock().since().ok_or("no BE")?;
    let limits = BUSY_LIMIT..BUSY_LIMIT + Duration::from_secs(1);
    assert!(limits.contains(&since), "given up after {since:?}");

    let waits = radio.set_beacon_method(BeaconMethod::Manual).await;
    assert!(is_waiting(&waits), "{waits:?}");
    radio.set_beacon_method(BeaconMethod::Manual).await?;
    let machine = modeled.lock().clone();
    assert_eq!(machine.too_early(), None, "a change came before the beacon");
    assert_eq!(machine.changes.len(), 1, "{:?}", machine.changes);
    Ok(())
}

/// A call or a packet of the other band can come first.
#[tokio::test(start_paused = true)]
async fn a_transmission_on_the_other_band_is_not_the_beacon() -> TestResult {
    let on_b = OnAir {
        begins: 100 * MS,
        lasts: 900 * MS,
        band: Band::B,
    };
    let beacon = OnAir {
        begins: 2_000 * MS,
        lasts: 300 * MS,
        band: Band::A,
    };
    for (on_air, is_sent) in [(vec![on_b, beacon], true), (vec![on_b], false)] {
        let machine = Machine {
            on_air,
            ..Machine::default()
        };
        let (modeled, mut radio) = connected(machine).await?;
        let sent = radio.send_aprs_beacon().await;
        assert_eq!(sent.is_ok(), is_sent, "{sent:?}");
        let machine = modeled.lock().clone();
        let since = machine.since().ok_or("no BE")?;
        assert!(since >= machine.is_over_after(), "{since:?}");
    }
    Ok(())
}

/// In DV Gateway Mode the radio refuses the squelch level at any time.
#[tokio::test(start_paused = true)]
async fn a_beacon_is_seen_in_dv_gateway_mode() -> TestResult {
    let machine = Machine {
        refuses_squelch: true,
        ..Machine::that_sends(700 * MS, 300 * MS)
    };
    let (modeled, mut radio) = connected(machine).await?;
    radio.send_aprs_beacon().await?;
    let since = modeled.lock().since().ok_or("no BE")?;
    let soon = 1_000 * MS..1_200 * MS;
    assert!(soon.contains(&since), "{since:?}");
    Ok(())
}

/// The radio refuses `BE` while the TNC is off. There is nothing to wait for
/// then.
#[tokio::test(start_paused = true)]
async fn nothing_waits_for_a_beacon_that_the_radio_has_refused() -> TestResult {
    let (_modeled, mut radio) = connected(Machine::default()).await?;
    radio.beacon = Beacon::Owed;
    let level = SquelchLevel::new(7)?;
    radio.set_squelch(Band::A, level).await?;
    assert_eq!(radio.beacon, Beacon::Owed, "the squelch has waited");

    let machine = Machine::that_sends(Duration::ZERO, Duration::from_secs(1));
    let (modeled, mut radio) = connected(machine).await?;
    modeled.lock().asked = Some(Instant::now());
    let refused = radio.press_beacon_key().await;
    let is_refusal = matches!(
        refused,
        Err(Error::Protocol(ProtocolError::NotAvailable { .. }))
    );
    assert!(is_refusal, "{refused:?}");
    assert_eq!(radio.beacon, Beacon::Over, "a refused beacon is waited for");
    Ok(())
}
