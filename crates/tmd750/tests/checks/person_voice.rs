//! A voice message. Only the radio records one, plays it and clears it.

use kenwood_tmd750::memory::voice_message::{VoiceMessageNumber, VoiceMessages, VoiceRepeat};
use kenwood_tmd750::radio::readiness::ControlHost;

use super::lists::text;
use super::person::{Guide, Person, Sitting};
use super::person_parts::Part;
use super::person_steps::Step;

/// The name that the library gives the recording.
pub(crate) const NAME: &str = "TEST";

/// The pause between two repetitions that somebody chooses, in seconds. It is
/// 10 before that.
pub(crate) const INTERVAL: u8 = 12;

/// The library reads a real recording and gives it a name, a restore leaves
/// both alone, and the recording is gone after the radio has cleared it.
pub(crate) async fn a_recording_is_read<H: ControlHost, P: Person>(
    sitting: &mut Sitting<'_, H>,
    guide: &mut Guide<'_, P>,
) {
    let set_up = async || {
        let before = sitting.file();
        let memory = sitting.radio().await?.back_up(&before).await?;
        let messages = VoiceMessages::read(&memory)?;
        let mut numbers = VoiceMessageNumber::ALL.into_iter();
        Ok((
            before,
            numbers.find(|number| messages.get(*number).is_none()),
        ))
    };
    let Some((before, number)) = guide.prepares(set_up).await else {
        return;
    };
    let Some(number) = number else {
        println!("This check needs an empty voice message, and all four are recorded.");
        return;
    };

    let mut is_recorded = false;
    let record = async |guide: &mut Guide<'_, P>| {
        guide.asks(&Step::Record(number)).await?;
        guide.asks(&Step::Repeat(number)).await?;
        let found = sitting.change(move |memory| {
            let mut messages = VoiceMessages::read(memory)?;
            let Some(message) = messages.get_mut(number) else {
                return Ok(None);
            };
            let found = message.clone();
            message.set_name(text(NAME)?);
            messages.store(memory)?;
            Ok(Some(found))
        });
        let Some(found) = found.await? else {
            guide.holds(false, format!("{number} is empty"));
            return Ok(());
        };
        is_recorded = true;
        let length = found.length_seconds();
        guide.holds(
            (1..=15).contains(&length),
            format!("the recording is {length} seconds long"),
        );
        let repeat = (found.repeat(), found.repeat_interval().seconds());
        guide.holds(
            repeat == (VoiceRepeat::TransmitUntilStopped, INTERVAL),
            format!("Repeat and its interval are {repeat:?}"),
        );
        let file = sitting.file();
        let _report = sitting.radio().await?.restore(file, &before).await?;
        Ok(())
    };
    guide.part(Part::Recording, record).await;
    if !is_recorded {
        return;
    }

    let play = async |guide: &mut Guide<'_, P>| guide.confirms(&Step::Play(number)).await;
    guide.part(Part::Playback, play).await;

    let mut is_cleared = false;
    let clear = async |guide: &mut Guide<'_, P>| {
        guide.asks(&Step::Clear(number)).await?;
        let messages = VoiceMessages::read(&sitting.read().await?)?;
        is_cleared = messages.get(number).is_none();
        guide.holds(is_cleared, format!("{number} still has a recording"));
        Ok(())
    };
    guide.part(Part::Clearing, clear).await;
    if !is_cleared {
        println!("{number} still has the recording of this check. Menu 310 clears it.");
    }
}
