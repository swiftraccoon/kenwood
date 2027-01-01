//! The guided test of the suite `hardware`, with a person who presses the keys
//! of the emulated radio.
//!
//! This person reads the texts of the display, and answers yes where only a
//! picture, a symbol, a number or a sound could tell. What somebody says into
//! the microphone does not arrive in the emulator. So the length of a recording
//! is written into the memory, as a radio does it.

use std::path::Path;
use std::time::Duration;

use kenwood_tmd750::memory::voice_message::VoiceMessageNumber;
use kenwood_tmd750::settings::Difference;
use kenwood_tmd750::transport::Interface;
use kenwood_tmd750::types::{Frequency, SelectableMode, StepCount, StepDirection, Tuning};
use kenwood_tmd750::{Change, Configuration, D750File, MemoryPart, Profile, Setting, TmD750};
use tmd750_emu::radio::{EmulatedRadio, Key, MemoryCard, Port};
use tokio::time::{sleep, timeout};

use super::card::press;
use super::dstar::in_time;
use super::one_call::BothPorts;
use super::support::{
    Failure, Findings, TestResult, connect, read_memory, switch_on, write_memory,
};
use crate::checks::commands::BANDS;
use crate::checks::lists::{self, put};
use crate::checks::one_call::{changed_in, regions_with};
use crate::checks::person::{Answer, PARTS, Person, Sitting, run};
use crate::checks::person_calls;
use crate::checks::person_card::{files, make_files};
use crate::checks::person_parts::{Check, Part};
use crate::checks::person_steps::{Kind, Step};
use crate::checks::person_voice::INTERVAL;

/// How long the display may take to show something else.
const SHOWN: Duration = Duration::from_millis(700);

/// How long the radio may take for everything after its start.
const STARTED: Duration = Duration::from_secs(3);

/// How long a key is held that does something else then.
const HELD: Duration = Duration::from_millis(1_500);

/// How long an import may take until the radio starts again.
const IMPORT: Duration = Duration::from_secs(120);

/// What the five keys below the display are for, in the order of the key KEY.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Radio,
    Aprs,
    Digital,
    Gps,
}

impl Page {
    const fn next(self) -> Self {
        match self {
            Self::Radio => Self::Aprs,
            Self::Aprs => Self::Digital,
            Self::Digital => Self::Gps,
            Self::Gps => Self::Radio,
        }
    }
}

/// How somebody follows the steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Manner {
    /// Does all of them, and presses PTT before each.
    Careful,
    /// Leaves every part out.
    Unwilling,
}

/// Somebody at the keys of the emulated radio.
struct AtTheKeys<'a> {
    emulated: &'a EmulatedRadio,
    manner: Manner,
    /// What the keys below the display are for. The radio stores that.
    page: Page,
    /// How often the radio had started at the last step.
    starts: u32,
    /// The steps so far.
    asked: Vec<Step>,
}

impl<'a> AtTheKeys<'a> {
    const fn new(emulated: &'a EmulatedRadio, manner: Manner) -> Self {
        Self {
            emulated,
            manner,
            page: Page::Radio,
            starts: 0,
            asked: Vec::new(),
        }
    }

    /// How often the program has said that something is wrong.
    fn remarks(&self) -> usize {
        let is_remark = |step: &&Step| matches!(step, Step::Wrong(_));
        self.asked.iter().filter(is_remark).count()
    }

    async fn press(&self, keys: &[Key]) -> TestResult {
        for key in keys {
            press(self.emulated, *key).await?;
        }
        sleep(SHOWN).await;
        Ok(())
    }

    async fn hold(&self, key: Key, time: Duration) -> TestResult {
        self.emulated.hold_key(key, time).await?;
        sleep(SHOWN).await;
        Ok(())
    }

    /// Turn the dial by one click.
    async fn click(&self, direction: StepDirection) -> TestResult {
        self.emulated.turn_dial(direction, StepCount::new(1)?)?;
        sleep(Duration::from_millis(400)).await;
        Ok(())
    }

    /// Go down by some lines of a list.
    async fn turn(&self, lines: u16) -> TestResult {
        for _line in 0..lines {
            self.click(StepDirection::Up).await?;
        }
        Ok(())
    }

    /// Go up in the list that stores a channel until this one is marked. The
    /// display gets the number of the marked one after the title.
    async fn turn_to_channel(&self, channel: u16) -> TestResult {
        let wanted = format!("{channel:>3}");
        for _click in 0..20 {
            let texts = self.emulated.take_display_texts()?;
            let title = texts
                .iter()
                .rposition(|text| text == "Store In The Memory Ch");
            if title.and_then(|title| texts.get(title + 1)) == Some(&wanted) {
                return Ok(());
            }
            self.click(StepDirection::Down).await?;
        }
        Err(format!("channel {channel} is not among the first in the list").into())
    }

    /// Open this menu.
    async fn open(&self, number: [Key; 3]) -> TestResult {
        self.press(&[Key::Menu]).await?;
        self.press(&number).await
    }

    /// Open Menu 310, and mark the line of a voice message.
    async fn open_voice_message(&self, number: VoiceMessageNumber) -> TestResult {
        self.open([Key::Digit3, Key::Digit1, Key::Digit0]).await?;
        self.turn(number as u16).await
    }

    /// Press KEY until the keys below the display are for this.
    async fn turn_to(&mut self, page: Page) -> TestResult {
        while self.page != page {
            self.press(&[Key::Names]).await?;
            self.page = self.page.next();
        }
        Ok(())
    }

    /// Select a file in this menu, and press OK until the radio starts again.
    async fn import(&self, menu: [Key; 3], confirmations: usize) -> TestResult {
        self.open(menu).await?;
        self.press(&vec![Key::Dial; confirmations]).await?;
        let starts = self.emulated.starts()?;
        let start = async {
            while self.emulated.starts()? == starts {
                self.press(&[Key::Ok]).await?;
            }
            Ok(())
        };
        let started = timeout(IMPORT, start).await;
        started.map_err(|_late| "the radio did not start again after the import")?
    }

    /// Whether the display has shown all these texts since the last step.
    fn shows(&self, wanted: &[&str]) -> Result<bool, Failure> {
        let texts = self.emulated.take_display_texts()?;
        println!("    the display: {texts:?}");
        let is_shown = |wanted: &&str| texts.iter().any(|text| text.contains(wanted));
        Ok(wanted.iter().all(is_shown))
    }

    /// Do what the step says, and tell whether it is as it asks.
    async fn follow(&mut self, step: &Step) -> Result<bool, Failure> {
        match step {
            Step::ImportRepeaters
            | Step::ImportCallsigns
            | Step::ImportHotspots
            | Step::ImportSettings => self.follow_check_1(step).await?,
            Step::NamedChannel
            | Step::NextRanges
            | Step::Position
            | Step::Station
            | Step::Message => return self.follow_check_2(step).await,
            Step::StorePosition
            | Step::SetTarget
            | Step::NameHotspot
            | Step::LockRepeater
            | Step::NameCallChannel
            | Step::StoreProfile(_) => self.follow_check_3(step).await?,
            Step::StartScan => self.hold(Key::Vfo, HELD).await?,
            Step::StoreRepeater(channel) => {
                self.press(&[Key::Function, Key::Memory]).await?;
                self.turn_to_channel(*channel).await?;
                self.press(&[Key::Dial, Key::Pm]).await?;
            }
            Step::DataModeOn | Step::DataModeOff => {
                self.turn_to(Page::Digital).await?;
                self.press(&[Key::Function, Key::LowPower]).await?;
            }
            Step::Record(_) | Step::Repeat(_) | Step::Play(_) | Step::Clear(_) => {
                return self.follow_check_5(step).await;
            }
            Step::CallShown => {
                sleep(STARTED).await;
                return self.shows(&["W1AW", "made up"]);
            }
            Step::ChooseEcho => {
                self.turn_to(Page::Digital).await?;
                self.hold(Key::Reverse, HELD).await?;
                // Reflector is marked, and then Use Reflector: that is the destination.
                self.press(&[Key::Dial]).await?;
                self.turn(3).await?;
                self.press(&[Key::Dial]).await?;
            }
            Step::Talk | Step::Echo => self.hold(Key::Ptt, HELD).await?,
            Step::WatchTheStart
            | Step::Picture
            | Step::Muted
            | Step::SquelchNumber(_)
            | Step::Wrong(_) => {}
        }
        Ok(true)
    }

    /// The files of the card.
    async fn follow_check_1(&self, step: &Step) -> TestResult {
        match step {
            Step::ImportRepeaters => {
                let menu = [Key::Digit8, Key::Digit1, Key::Digit2];
                self.import(menu, 2).await
            }
            Step::ImportCallsigns => {
                let menu = [Key::Digit8, Key::Digit1, Key::Digit3];
                self.import(menu, 1).await
            }
            Step::ImportHotspots => {
                let menu = [Key::Digit8, Key::Digit1, Key::Digit4];
                self.import(menu, 1).await
            }
            _settings => {
                let menu = [Key::Digit8, Key::Digit1, Key::Digit0];
                self.import(menu, 1).await
            }
        }
    }

    /// What the display shows.
    async fn follow_check_2(&mut self, step: &Step) -> Result<bool, Failure> {
        match step {
            Step::NamedChannel => self.shows(&["Zürich"]),
            Step::Position => {
                self.turn_to(Page::Gps).await?;
                self.press(&[Key::Tone]).await?;
                self.shows(&["NEWINGTON"])
            }
            Step::Station => {
                self.press(&[Key::Pm]).await?;
                self.turn_to(Page::Aprs).await?;
                self.press(&[Key::LowPower]).await?;
                self.shows(&["W1AW"])
            }
            Step::Message => {
                self.press(&[Key::Pm, Key::Reverse, Key::Dial]).await?;
                self.shows(&["W1AW", "made up"])
            }
            _ranges => {
                for _range in 0..4 {
                    self.press(&[Key::Function, Key::SelectA]).await?;
                }
                Ok(true)
            }
        }
    }

    /// What the keys store.
    async fn follow_check_3(&mut self, step: &Step) -> TestResult {
        use Key::{Dial, Digit0, Digit1, Digit2, Digit3, Digit4};
        match step {
            Step::StorePosition => {
                self.turn_to(Page::Aprs).await?;
                self.press(&[Key::LowPower, Key::Function, Key::LowPower])
                    .await?;
                // The list opens at the first number without a name.
                self.press(&[Dial, Key::Pm]).await
            }
            Step::SetTarget => {
                self.turn_to(Page::Gps).await?;
                self.press(&[Key::Tone]).await?;
                // The list opens at the number that was stored last: 2. The target is 1.
                self.click(StepDirection::Down).await?;
                self.press(&[Key::Reverse, Key::Pm]).await
            }
            Step::NameHotspot => {
                self.open([Digit2, Digit3, Digit0]).await?;
                self.press(&[Key::Tone]).await?;
                self.press(&[Dial]).await?;
                self.press(&[Digit2, Digit3, Digit4]).await?;
                self.press(&[Dial]).await?;
                self.press(&[Key::Reverse, Key::Pm]).await
            }
            Step::LockRepeater => {
                self.open([Digit2, Digit1, Digit0]).await?;
                for _list in 0..3 {
                    self.press(&[Dial]).await?;
                }
                self.press(&[Key::Ok, Key::Pm]).await
            }
            Step::StoreProfile(profile) => {
                let store = match profile {
                    Profile::Pm1 => Key::Tone,
                    Profile::Pm2 => Key::Reverse,
                    other => return Err(format!("no key for {other}").into()),
                };
                self.press(&[Key::Function, Key::Pm]).await?;
                self.press(&[store]).await
            }
            _call_channel => {
                self.open([Digit2, Digit0, Digit4]).await?;
                self.press(&[Key::Tone]).await?;
                self.press(&[Dial]).await?;
                self.press(&[Digit2, Digit3, Digit4]).await?;
                self.press(&[Dial]).await?;
                self.press(&[Key::Pm]).await
            }
        }
    }

    /// A voice message.
    async fn follow_check_5(&self, step: &Step) -> Result<bool, Failure> {
        match step {
            Step::Record(number) => {
                self.open_voice_message(*number).await?;
                self.press(&[Key::Ok]).await?;
                self.hold(Key::Ptt, HELD).await?;
                self.press(&[Key::Menu, Key::Pm]).await?;
                self.has_a_recording(*number).await?;
            }
            Step::Repeat(number) => {
                self.open_voice_message(*number).await?;
                self.press(&[Key::Tone]).await?;
                // Repeat is the next line, and then Repeat Interval. A click is one
                // second there.
                for clicks in [1, u16::from(INTERVAL - 10)] {
                    self.turn(1).await?;
                    self.press(&[Key::Dial]).await?;
                    self.turn(clicks).await?;
                    self.press(&[Key::Dial]).await?;
                }
                self.press(&[Key::Menu, Key::Pm]).await?;
            }
            Step::Play(number) => {
                self.open_voice_message(*number).await?;
                self.press(&[Key::Reverse]).await?;
                self.press(&[Key::Pm]).await?;
                return self.shows(&["TEST"]);
            }
            Step::Clear(number) => {
                self.open_voice_message(*number).await?;
                self.press(&[Key::Pf2]).await?;
                self.press(&[Key::Ok]).await?;
                self.press(&[Key::Pm]).await?;
            }
            _other => {}
        }
        Ok(true)
    }

    /// Give a voice message a length, as if somebody had said something.
    async fn has_a_recording(&self, number: VoiceMessageNumber) -> TestResult {
        const LENGTHS: u32 = 0x4_CE00 + 17;
        let before = read_memory(self.emulated).await?;
        let mut after = before.clone();
        put(&mut after, LENGTHS + 32 * number as u32, &[3])?;
        let _memory = write_memory(self.emulated, &before.replacements(&after)?).await?;
        Ok(())
    }
}

impl Person for AtTheKeys<'_> {
    async fn answer(&mut self, step: &Step) -> Result<Answer, Failure> {
        println!("  {step:?}");
        self.asked.push(step.clone());
        if self.manner == Manner::Unwilling {
            return Ok(Answer::Skip);
        }
        if matches!(step, Step::Wrong(_)) {
            return Ok(Answer::Yes);
        }
        let starts = self.emulated.starts()?;
        if starts != self.starts {
            self.starts = starts;
            sleep(STARTED).await;
        }
        // It would leave the list that the step before has opened.
        let begins_in_a_list = matches!(step, Step::Station | Step::Message);
        if !begins_in_a_list {
            self.hold(Key::Ptt, Duration::from_millis(300)).await?;
        }
        let is_so = self.follow(step).await?;
        println!("    then: {:?}", self.emulated.take_display_texts()?);
        // Only a question can be answered with no.
        Ok(match step.kind() {
            Kind::Question | Kind::Glance if !is_so => Answer::No,
            _ => Answer::Yes,
        })
    }
}

/// A radio as the suite `hardware` leaves it to the checks, and the files.
struct Rehearsal {
    emulated: EmulatedRadio,
    tm_d750: TmD750<BothPorts>,
    files: tempfile::TempDir,
}

/// What the radio held before, in a file.
const SAVED: &str = "before.d750";

/// The folder with the files of the card.
const CARD: &str = "card";

/// The emulator has no port at the main unit: [`BothPorts`] uses Bluetooth in
/// its place.
const FREE_PORT: Interface = Interface::MainUnitUsb;

/// Everything that the checks change.
fn all_parts() -> Vec<MemoryPart> {
    let mut parts = PARTS.to_vec();
    parts.push(MemoryPart::StartupPicture(Profile::PmOff));
    parts
}

fn read_file(path: &Path) -> Result<Configuration, Failure> {
    let file = D750File::from_bytes(&std::fs::read(path)?)?;
    Ok(Configuration::from_d750(&file)?)
}

impl Rehearsal {
    async fn new() -> Result<Self, Failure> {
        let emulated = switch_on()?;
        let files = tempfile::tempdir()?;
        let mut tm_d750 = BothPorts::main_unit_of(&emulated).await?;
        let mut changes = vec![Setting::SdCardSlot.to("Operation Panel")?];
        for profile in Profile::ALL {
            changes.push(Setting::TxInhibit.to("On")?.in_profile(profile));
            changes.push(Setting::AprsBeaconMethod.to("Manual")?.in_profile(profile));
        }
        let as_new = files.path().join("new.d750");
        let _report = tm_d750.change_settings(as_new, changes).await?;
        let saved = files.path().join(SAVED);
        let _memory = tm_d750.back_up_with(saved, &all_parts()).await?;
        Ok(Self {
            emulated,
            tm_d750,
            files,
        })
    }

    /// Make the files for the card, and put a card with them into the radio.
    async fn put_in_a_card(&mut self) -> TestResult {
        let mut own = read_file(&self.files.path().join(SAVED))?;
        lists::fill(&mut own)?;
        let folder = self.files.path().join(CARD);
        let files_of_calls = self.files.path();
        let mut sitting = Sitting::new(&mut self.tm_d750, files_of_calls, None, FREE_PORT);
        make_files(&mut sitting, &own, &folder).await?;
        let mut card = MemoryCard::new();
        for file in files() {
            card.write(&file, std::fs::read(folder.join(&file))?)?;
        }
        self.emulated.insert_card(card)?;
        Ok(())
    }

    /// Lead somebody through these checks. Returns the parts that were not done,
    /// how often something was wrong, and the outcome.
    async fn run(
        &mut self,
        checks: &[Check],
        manner: Manner,
    ) -> Result<(Vec<Part>, usize, TestResult), Failure> {
        println!("\n{manner:?}: {checks:?}");
        let folder = tempfile::tempdir_in(self.files.path())?;
        let card = self.files.path().join(CARD);
        let mut person = AtTheKeys::new(&self.emulated, manner);
        let radio = &mut self.tm_d750;
        let mut sitting = Sitting::new(radio, folder.path(), Some(&card), FREE_PORT);
        let mut findings = Findings::default();
        let left = run(&mut sitting, checks, &mut person, &mut findings).await;
        Ok((left, person.remarks(), findings.conclude()))
    }

    /// Put back what the radio held, as the suite `hardware` does, and check that
    /// it is all of it, and that nothing went on the air.
    async fn put_back(&mut self) -> TestResult {
        let transmissions = self.emulated.take_transmissions()?;
        assert_eq!(transmissions, [], "PTT reached the transmitter");
        let mut radio = self.tm_d750.connect().await?;
        radio.receive().await?;
        radio.close().await?;
        let files = tempfile::tempdir()?;
        let saved = self.files.path().join(SAVED);
        let after = files.path().join("after.d750");
        let parts = all_parts();
        let report = self.tm_d750.restore_with(after, &saved, &parts).await?;
        let kept = report.kept().iter().filter_map(Difference::to_change);
        let kept: Vec<_> = kept
            .map(Change::allow_transmit)
            .map(Change::allow_disconnect)
            .map(Change::allow_shell_commands)
            .collect();
        let changed = files.path().join("kept.d750");
        let _report = self.tm_d750.change_settings(changed, kept).await?;
        let regions = regions_with(&parts);
        let memory = self.tm_d750.read_memory(&regions).await?;
        let changed = changed_in(&read_file(&saved)?, &memory, &regions)?;
        assert_eq!(changed, Vec::<String>::new(), "the memory is as before");
        Ok(())
    }
}

/// The parts of all checks that have a step.
fn parts_with_steps() -> Vec<Part> {
    let parts = Check::ALL.into_iter().flat_map(Check::parts).copied();
    parts.filter(|part| *part != Part::CardSeen).collect()
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn every_part_is_right_when_somebody_follows_the_steps() -> TestResult {
    let test = async {
        let mut rehearsal = Rehearsal::new().await?;
        rehearsal.put_in_a_card().await?;
        let (left, remarks, outcome) = rehearsal.run(&Check::ALL, Manner::Careful).await?;
        assert_eq!((left, remarks), (Vec::new(), 0), "every part is right");
        outcome?;
        rehearsal.put_back().await
    };
    in_time(Box::pin(test)).await
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn every_part_can_be_left_out() -> TestResult {
    let test = async {
        let mut rehearsal = Rehearsal::new().await?;
        rehearsal.put_in_a_card().await?;
        let (left, remarks, outcome) = rehearsal.run(&Check::ALL, Manner::Unwilling).await?;
        assert_eq!((left, remarks), (parts_with_steps(), 0), "all are left out");
        outcome?;
        rehearsal.put_back().await
    };
    in_time(Box::pin(test)).await
}

/// Hold PTT for ten seconds from the next start on.
async fn hold_ptt_at_the_next_start(emulated: &EmulatedRadio) -> TestResult {
    let starts = emulated.starts()?;
    while emulated.starts()? == starts {
        sleep(Duration::from_millis(20)).await;
    }
    emulated.hold_key(Key::Ptt, Duration::from_secs(10)).await?;
    Ok(())
}

/// While the radio starts into Terminal Mode, in that mode with each band, and
/// while it starts out of it. TX Inhibit is off only together with that mode.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn ptt_transmits_nothing_around_the_calls() -> TestResult {
    let test = async {
        let mut rehearsal = Rehearsal::new().await?;
        let emulated = &rehearsal.emulated;
        let folder = rehearsal.files.path();
        let mut sitting = Sitting::new(&mut rehearsal.tm_d750, folder, None, FREE_PORT);
        let (began, held) = tokio::join!(
            person_calls::begin(&mut sitting),
            hold_ptt_at_the_next_start(emulated)
        );
        began.and(held)?;
        for select in [Key::SelectB, Key::SelectA] {
            press(emulated, select).await?;
            emulated.hold_key(Key::Ptt, HELD).await?;
            sleep(STARTED).await;
        }
        let (ended, held) = tokio::join!(
            person_calls::end(&mut sitting),
            hold_ptt_at_the_next_start(emulated)
        );
        ended.and(held)?;
        rehearsal.put_back().await
    };
    in_time(Box::pin(test)).await
}

/// In the air band, where band B is during the calls. In the bands for amateur
/// radio the same key transmits, so this test would notice it.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn ptt_transmits_nothing_in_the_air_band() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut heard = Vec::new();
    for (hz, mode) in [
        (118_000_000, SelectableMode::Am),
        (146_550_000, SelectableMode::Fm),
    ] {
        for band in BANDS {
            let tuning = Tuning::new(Frequency::new(hz)?, mode);
            let _record = radio.tune(band, &tuning).await?;
        }
        for select in [Key::SelectA, Key::SelectB] {
            press(&emulated, select).await?;
            emulated.hold_key(Key::Ptt, HELD).await?;
            sleep(STARTED).await;
        }
        heard.push(emulated.take_transmissions()?.len());
    }
    assert_eq!(heard, [0, 2], "only where the radio can transmit");
    Ok(())
}
