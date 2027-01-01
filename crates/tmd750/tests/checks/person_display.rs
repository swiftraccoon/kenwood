//! What the display shows after a change. No command reads the display.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use kenwood_tmd750::radio::readiness::ControlHost;
use kenwood_tmd750::types::{MemoryChannelAddress, SelectableMode, SquelchLevel, Tuning};
use kenwood_tmd750::{Band, Channels, Configuration, Setting, StartupPicture};
use tokio::time::sleep;

use super::person::{Guide, Person, Sitting, fill};
use super::person_parts::Part;
use super::person_steps::Step;
use super::tuning::fm;
use super::{Failure, TestResult, tasks};

/// The channel with the name, and its frequency.
const CHANNEL: u16 = 1;
const NAMED: u32 = 146_550_000;

/// Squelch levels with the number that the display shows for each while S-Meter
/// Squelch (Menu 103) is on: the lowest and the highest level of each number.
/// [`Setting::SMeterSquelchA`] says the same.
const NUMBERS: [(u8, u8); 18] = [
    (0, 0),
    (1, 1),
    (3, 1),
    (4, 2),
    (6, 2),
    (7, 3),
    (10, 3),
    (11, 4),
    (14, 4),
    (15, 5),
    (18, 5),
    (19, 6),
    (22, 6),
    (23, 7),
    (26, 7),
    (27, 8),
    (30, 8),
    (31, 9),
];

/// The squelch level afterwards.
const CLOSED: u8 = 5;

/// The start-up picture: white above and black below, with a color in each
/// corner.
fn picture() -> Result<StartupPicture, Failure> {
    const CORNER: u32 = 60;
    let (right, below) = (
        StartupPicture::WIDTH - CORNER,
        StartupPicture::HEIGHT - CORNER,
    );
    let mut pixels = Vec::new();
    for row in 0..StartupPicture::HEIGHT {
        for column in 0..StartupPicture::WIDTH {
            let is_left = column < CORNER;
            let is_right = column >= right;
            pixels.extend(match () {
                () if row < CORNER && is_left => [255, 0, 0],
                () if row < CORNER && is_right => [0, 255, 0],
                () if row >= below && is_left => [0, 0, 255],
                () if row >= below && is_right => [255, 255, 0],
                () if row < StartupPicture::HEIGHT / 2 => [255, 255, 255],
                () => [0, 0, 0],
            });
        }
    }
    Ok(StartupPicture::from_rgb(&pixels)?)
}

/// Store what the display is to show: a channel with a name, a position as the
/// target point, an APRS station with a message, and three settings.
fn store(memory: &mut Configuration) -> TestResult {
    fill(memory)?;
    let channel = MemoryChannelAddress::regular(CHANNEL)?;
    let narrow = Tuning::new(fm(NAMED)?.frequency, SelectableMode::Nfm);
    let mut channels = Channels::read(memory)?;
    channels.set(channel, narrow)?;
    channels.set_name(channel, "Zürich".parse()?);
    channels.store(memory)?;
    memory.change_settings([
        Setting::Mute.to("On")?,
        Setting::SMeterSquelchA.to("On")?,
        Setting::BandAShow220.to("Off")?,
    ])?;
    Ok(())
}

/// The display shows a start-up picture, a name with an umlaut, narrow FM, the
/// signs for mute and for the target point, the numbers of the S-meter squelch,
/// and what the APRS lists hold.
pub(crate) async fn the_display_shows_it<H: ControlHost, P: Person>(
    sitting: &mut Sitting<'_, H>,
    guide: &mut Guide<'_, P>,
) {
    let set_up = async || sitting.change(store).await;
    if guide.prepares(set_up).await.is_none() {
        return;
    }

    let show_picture = async |guide: &mut Guide<'_, P>| {
        guide.asks(&Step::WatchTheStart).await?;
        let file = sitting.file();
        let radio = sitting.radio().await?;
        let _report = radio.change_startup_picture(file, &picture()?).await?;
        guide.confirms(&Step::Picture).await
    };
    guide.part(Part::Picture, show_picture).await;

    let show_channel = async |guide: &mut Guide<'_, P>| {
        let mut radio = sitting.connect().await?;
        tasks::prepare(&mut radio).await?;
        let channel = MemoryChannelAddress::regular(CHANNEL)?;
        radio.recall_channel(Band::A, channel).await?;
        radio.close().await?;
        guide.confirms(&Step::NamedChannel).await
    };
    guide.part(Part::NamedChannel, show_channel).await;

    let show_mute = async |guide: &mut Guide<'_, P>| guide.confirms(&Step::Muted).await;
    guide.part(Part::Mute, show_mute).await;

    let show_numbers = async |guide: &mut Guide<'_, P>| {
        let mut radio = sitting.connect().await?;
        for (level, number) in NUMBERS {
            let level = SquelchLevel::new(level)?;
            radio.set_squelch(Band::A, level).await?;
            let is_shown = guide.sees(&Step::SquelchNumber(number)).await?;
            guide.holds(is_shown, format!("level {level} is not {number}"));
        }
        let closed = SquelchLevel::new(CLOSED)?;
        radio.set_squelch(Band::A, closed).await?;
        radio.close().await?;
        Ok(())
    };
    guide.part(Part::SquelchNumbers, show_numbers).await;

    let show_ranges = async |guide: &mut Guide<'_, P>| the_ranges_of_band_a(sitting, guide).await;
    guide.part(Part::Ranges, show_ranges).await;

    for (part, step) in [
        (Part::Position, Step::Position),
        (Part::Station, Step::Station),
        (Part::Message, Step::Message),
    ] {
        let show_list = async |guide: &mut Guide<'_, P>| guide.confirms(&step).await;
        guide.part(part, show_list).await;
    }
}

/// Look at the frequency of band A while somebody takes it through its ranges
/// at the panel. One of them is left out.
async fn the_ranges_of_band_a<H: ControlHost, P: Person>(
    sitting: &mut Sitting<'_, H>,
    guide: &mut Guide<'_, P>,
) -> TestResult {
    let mut radio = sitting.connect().await?;
    tasks::prepare(&mut radio).await?;
    let is_done = AtomicBool::new(false);
    let mut hundreds = BTreeSet::new();
    // No command is dropped midway: the loop looks at the flag between two.
    let watch = async {
        while !is_done.load(Ordering::Relaxed) {
            let frequency = radio.get_frequency(Band::A).await?;
            let _is_new = hundreds.insert(frequency.as_hz() / 100_000_000);
            sleep(Duration::from_millis(200)).await;
        }
        Ok::<_, Failure>(())
    };
    let act = async {
        let asked = guide.asks(&Step::NextRanges).await;
        is_done.store(true, Ordering::Relaxed);
        asked
    };
    let (asked, watched) = tokio::join!(act, watch);
    asked?;
    watched?;
    tasks::prepare(&mut radio).await?;
    radio.close().await?;
    let expected = BTreeSet::from([1, 4]);
    guide.holds(
        hundreds == expected,
        format!("band A was at {hundreds:?} hundred MHz, not at {expected:?}"),
    );
    Ok(())
}
