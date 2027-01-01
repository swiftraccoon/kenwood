//! The checks that need somebody at the radio, who presses its keys and says
//! what its display shows and its speaker plays.
//!
//! On a radio that is whoever sits at the terminal. In the emulator it is a
//! script: it presses the emulated keys, reads the texts of the display, and
//! answers yes where only a picture or a sound could tell.
//!
//! A [`Check`] has [`Part`]s. A part sets the radio up, asks for one or more
//! [`Step`]s, and looks at what the radio has afterwards. So a part can begin
//! again, or be left out, without the others.

use std::fmt::{self, Display};
use std::path::{Path, PathBuf};
use std::time::Duration;

use kenwood_tmd750::memory::position::PositionMemory;
use kenwood_tmd750::memory::{AccessPointList, PairedDeviceList};
use kenwood_tmd750::radio::readiness::ControlHost;
use kenwood_tmd750::transport::Interface;
use kenwood_tmd750::{Configuration, MemoryPart, Radio, TmD750};

use super::one_call::regions_with;
use super::person_parts::{Check, Part};
use super::person_steps::Step;
use super::{
    Failure, Findings, TestResult, lists, person_calls, person_card, person_display, person_keys,
    person_modes, person_voice,
};

/// What the checks change besides what a standard backup has. A start-up
/// picture is not among it.
pub(crate) const PARTS: [MemoryPart; 4] = [
    MemoryPart::AccessPoints,
    MemoryPart::PairedDevices,
    MemoryPart::PositionMemory,
    MemoryPart::ReceivedLists,
];

/// How long the radio may take until it answers after a start.
const START: Duration = Duration::from_secs(90);

/// The radio of one run, and the places of its files.
pub(crate) struct Sitting<'a, H: ControlHost> {
    tm_d750: &'a mut TmD750<H>,
    /// Where each call saves what the radio held before.
    folder: &'a Path,
    /// The folder whose files are on the card, if there are any.
    pub(crate) card: Option<&'a Path>,
    /// A port of the radio at which no program is.
    pub(crate) free_port: Interface,
    /// How many files are in `folder`.
    files: usize,
}

impl<'a, H: ControlHost> Sitting<'a, H> {
    pub(crate) const fn new(
        tm_d750: &'a mut TmD750<H>,
        folder: &'a Path,
        card: Option<&'a Path>,
        free_port: Interface,
    ) -> Self {
        Self {
            tm_d750,
            folder,
            card,
            free_port,
            files: 0,
        }
    }

    /// The name of a new file.
    pub(crate) fn file(&mut self) -> PathBuf {
        self.files += 1;
        self.folder.join(format!("person {}.d750", self.files))
    }

    /// The radio, once it answers. It may still be starting: somebody can have
    /// turned it off and on.
    pub(crate) async fn radio(&mut self) -> Result<&mut TmD750<H>, Failure> {
        let _identity = self.tm_d750.wait_until_ready(START).await?;
        Ok(self.tm_d750)
    }

    /// A connection for commands.
    pub(crate) async fn connect(&mut self) -> Result<Radio<H::Connection>, Failure> {
        Ok(self.radio().await?.connect().await?)
    }

    /// Change the memory of the radio, and give what `change` returns. The radio
    /// starts again.
    pub(crate) async fn change<T: Send + 'static>(
        &mut self,
        change: impl FnOnce(&mut Configuration) -> Result<T, Failure> + Send + 'static,
    ) -> Result<T, Failure> {
        let file = self.file();
        let radio = self.radio().await?;
        let report = radio.change_memory_with(file, &PARTS, change).await?;
        Ok(report.into_value())
    }

    /// Read all that a standard backup has, and the [`PARTS`]. The radio starts
    /// again.
    pub(crate) async fn read(&mut self) -> Result<Configuration, Failure> {
        let radio = self.radio().await?;
        Ok(radio.read_memory(&regions_with(&PARTS)).await?)
    }
}

/// Lead `person` through these checks, and say what came of them. Returns the
/// parts that were not done.
pub(crate) async fn run<H: ControlHost>(
    sitting: &mut Sitting<'_, H>,
    checks: &[Check],
    person: &mut impl Person,
    findings: &mut Findings,
) -> Vec<Part> {
    let mut guide = Guide::new(person, checks);
    for check in checks {
        if guide.is_over() {
            break;
        }
        println!("\n== {check} ==");
        match check {
            Check::Card => person_card::the_radio_takes_the_files(sitting, &mut guide).await,
            Check::Display => person_display::the_display_shows_it(sitting, &mut guide).await,
            Check::Keys => person_keys::the_library_reads_it(sitting, &mut guide).await,
            Check::Modes => person_modes::the_modes_are_followed(sitting, &mut guide).await,
            Check::Voice => person_voice::a_recording_is_read(sitting, &mut guide).await,
            Check::Calls => person_calls::the_computer_is_called(sitting, &mut guide).await,
        }
    }
    guide.conclude(findings)
}

/// Store made-up lists in place of those of the radio. The profile in use has
/// the first position as its target point.
pub(crate) fn fill(memory: &mut Configuration) -> TestResult {
    AccessPointList::default().store(memory)?;
    PairedDeviceList::default().store(memory)?;
    lists::fill(memory)?;
    let mut positions = PositionMemory::read(memory)?;
    let first = positions.iter().next().map(|(number, _position)| number);
    positions.set_target(memory.active_profile()?, first)?;
    positions.store(memory)?;
    Ok(())
}

/// What somebody at the radio answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    /// It is done, or it is as the question says.
    Yes,
    /// It is not as the question says.
    No,
    /// This part has to begin again.
    Again,
    /// This part is left out.
    Skip,
    /// The run ends here.
    Stop,
}

/// Somebody at the radio.
pub(crate) trait Person {
    /// Show what is to be done, or a question, and wait for the answer.
    async fn answer(&mut self, step: &Step) -> Result<Answer, Failure>;
}

/// Why a part ends before its last step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Turn {
    Again,
    Skip,
    Stop,
}

impl Display for Turn {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Again => "the part begins again",
            Self::Skip => "the part is left out",
            Self::Stop => "the run ends here",
        })
    }
}

impl std::error::Error for Turn {}

/// What came of a part.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Outcome {
    Right,
    Wrong(Vec<String>),
    NotDone,
}

/// Looks for one deed in the memory of the radio, and says what is wrong.
type Look<'a> = Box<dyn Fn(&Configuration) -> Result<Vec<String>, Failure> + Send + Sync + 'a>;

/// One of several parts for which the radio is read once, because each reading
/// takes a quarter of a minute or more.
pub(crate) struct Deed<'a> {
    part: Part,
    step: Step,
    look: Look<'a>,
}

impl<'a> Deed<'a> {
    pub(crate) fn new(
        part: Part,
        step: Step,
        look: impl Fn(&Configuration) -> Result<Vec<String>, Failure> + Send + Sync + 'a,
    ) -> Self {
        Self {
            part,
            step,
            look: Box::new(look),
        }
    }
}

/// Leads somebody through the parts of the checks, and keeps what came of them.
///
/// After an error, or when the person ends the run, the radio is left alone.
pub(crate) struct Guide<'a, P> {
    person: &'a mut P,
    /// Every part of the run, in its order.
    parts: Vec<(Part, Outcome)>,
    /// What is wrong in this try of a part.
    wrong: Vec<String>,
    /// Whether the person has ended the run.
    is_stopped: bool,
    /// The error that has ended it.
    error: Option<Failure>,
}

impl<'a, P: Person> Guide<'a, P> {
    /// A guide for this person. No part is done yet.
    fn new(person: &'a mut P, checks: &[Check]) -> Self {
        let parts = checks.iter().flat_map(|check| check.parts());
        Self {
            person,
            parts: parts.map(|part| (*part, Outcome::NotDone)).collect(),
            wrong: Vec::new(),
            is_stopped: false,
            error: None,
        }
    }

    /// Whether nothing more is to be done.
    const fn is_over(&self) -> bool {
        self.is_stopped || self.error.is_some()
    }

    /// Set the radio up for the parts that follow. `None` means that they are not
    /// to be done: the run is over, or `set_up` has failed and ends it.
    pub(crate) async fn prepares<T>(
        &mut self,
        set_up: impl AsyncFnOnce() -> Result<T, Failure>,
    ) -> Option<T> {
        if self.is_over() {
            return None;
        }
        set_up().await.map_err(|error| self.fails(error)).ok()
    }

    /// End the run with this error.
    pub(crate) fn fails(&mut self, error: Failure) {
        let _first = self.error.get_or_insert(error);
    }

    /// Do one part. `attempt` sets the radio up, asks for the steps, and looks
    /// at the radio. It runs once more when the person wants to begin again.
    pub(crate) async fn part(
        &mut self,
        part: Part,
        mut attempt: impl AsyncFnMut(&mut Self) -> TestResult,
    ) {
        let outcome = loop {
            if let Some(outcome) = self.once(&mut attempt).await {
                break outcome;
            }
        };
        self.note(part, outcome);
    }

    /// Ask for several deeds, and then `read` the radio once to look at them. Those
    /// that begin again are read together, too.
    pub(crate) async fn together(
        &mut self,
        mut deeds: Vec<Deed<'_>>,
        mut read: impl AsyncFnMut() -> Result<Configuration, Failure>,
    ) {
        while !deeds.is_empty() {
            let mut done = Vec::new();
            for deed in deeds {
                let outcome = loop {
                    let ask = async |guide: &mut Self| guide.asks(&deed.step).await;
                    if let Some(outcome) = self.once(ask).await {
                        break outcome;
                    }
                };
                if outcome == Outcome::Right {
                    done.push(deed);
                } else {
                    self.note(deed.part, outcome);
                }
            }
            deeds = Vec::new();
            if done.is_empty() {
                return;
            }
            let Some(now) = self.prepares(&mut read).await else {
                return;
            };
            for deed in done {
                let look = async |guide: &mut Self| {
                    guide.wrong.extend((deed.look)(&now)?);
                    Ok(())
                };
                match self.once(look).await {
                    Some(outcome) => self.note(deed.part, outcome),
                    None => deeds.push(deed),
                }
            }
        }
    }

    /// Try a part once. `None` means that it has to begin again.
    async fn once(
        &mut self,
        attempt: impl AsyncFnOnce(&mut Self) -> TestResult,
    ) -> Option<Outcome> {
        if self.is_over() {
            return Some(Outcome::NotDone);
        }
        self.wrong.clear();
        let mut ended = attempt(self).await;
        let wrong = std::mem::take(&mut self.wrong);
        if ended.is_ok() && !wrong.is_empty() {
            ended = self.asks(&Step::Wrong(wrong.join("\n"))).await;
        }
        let is_done = ended.is_ok();
        if let Err(error) = ended {
            match error.downcast_ref() {
                Some(Turn::Again) => return None,
                Some(Turn::Skip) => return Some(Outcome::NotDone),
                Some(Turn::Stop) => self.is_stopped = true,
                None => self.fails(error),
            }
        }
        // What was wrong before the end of the run stays noted.
        Some(match (wrong.is_empty(), is_done) {
            (false, _) => Outcome::Wrong(wrong),
            (true, true) => Outcome::Right,
            (true, false) => Outcome::NotDone,
        })
    }

    /// Ask for something to be done, and wait until it is.
    ///
    /// # Errors
    ///
    /// An error ends the part, also when the person wants that.
    pub(crate) async fn asks(&mut self, step: &Step) -> TestResult {
        let _is_done = self.sees(step).await?;
        Ok(())
    }

    /// Ask whether something is so.
    ///
    /// # Errors
    ///
    /// An error ends the part, also when the person wants that.
    pub(crate) async fn sees(&mut self, step: &Step) -> Result<bool, Failure> {
        let turn = match self.person.answer(step).await? {
            Answer::Yes => return Ok(true),
            Answer::No => return Ok(false),
            Answer::Again => Turn::Again,
            Answer::Skip => Turn::Skip,
            Answer::Stop => Turn::Stop,
        };
        Err(turn.into())
    }

    /// Ask whether something is so. No is a difference.
    ///
    /// # Errors
    ///
    /// An error ends the part, also when the person wants that.
    pub(crate) async fn confirms(&mut self, step: &Step) -> TestResult {
        let is_so = self.sees(step).await?;
        self.holds(is_so, "the answer was no");
        Ok(())
    }

    /// Note what is wrong unless `condition` holds.
    pub(crate) fn holds(&mut self, condition: bool, what: impl Display) {
        if !condition {
            self.wrong.push(what.to_string());
        }
    }

    fn note(&mut self, part: Part, outcome: Outcome) {
        match self.parts.iter_mut().find(|(other, _)| *other == part) {
            Some((_, noted)) => *noted = outcome,
            None => self.parts.push((part, outcome)),
        }
    }

    /// Say what came of every part, and put it into `findings`. A part that was
    /// not done is no difference, and is returned.
    fn conclude(self, findings: &mut Findings) -> Vec<Part> {
        let mut left = Vec::new();
        println!("\nWhat came of each part:");
        for (part, outcome) in self.parts {
            match outcome {
                Outcome::Right => {
                    println!("  right     {part}");
                    findings.holds(true, part);
                }
                Outcome::Wrong(differences) => {
                    println!("  WRONG     {part}");
                    for difference in differences {
                        println!("            {difference}");
                        findings.holds(false, format!("{part}: {difference}"));
                    }
                }
                Outcome::NotDone => {
                    println!("  not done  {part}");
                    left.push(part);
                }
            }
        }
        if let Some(error) = self.error {
            println!("  ERROR     {error}");
            findings.holds(false, format!("the run ended with an error: {error}"));
        }
        left
    }
}

#[cfg(test)]
mod tests {
    use std::future::ready;
    use std::iter::Copied;
    use std::slice::Iter;

    use super::{Answer, Failure, Guide, Outcome, Part, Person, Step};

    /// Gives these answers, one for each step.
    struct Answers<'a>(Copied<Iter<'a, Answer>>);

    impl Person for Answers<'_> {
        fn answer(&mut self, _step: &Step) -> impl Future<Output = Result<Answer, Failure>> {
            ready(self.0.next().ok_or_else(|| "nobody answers".into()))
        }
    }

    /// Two parts with a question each. After a no comes the remark that something
    /// is wrong, which is answered, too.
    #[tokio::test]
    async fn every_answer_leads_on_as_it_says() {
        use Answer::{Again, No, Skip, Stop, Yes};
        use Outcome::{NotDone, Right};

        let wrong = Outcome::Wrong(vec!["the answer was no".to_owned()]);
        for (answers, first, second) in [
            (&[Yes, Yes][..], Right, Right),
            (&[Again, Yes, Yes], Right, Right),
            (&[Skip, Yes], NotDone, Right),
            (&[Stop], NotDone, NotDone),
            (&[No, Yes, Yes], wrong.clone(), Right),
            (&[No, Again, Yes, Yes], Right, Right),
            (&[No, Skip, Yes], NotDone, Right),
            (&[No, Stop], wrong, NotDone),
            // Nobody gives the second answer.
            (&[Yes], Right, NotDone),
        ] {
            let mut person = Answers(answers.iter().copied());
            let mut guide = Guide::new(&mut person, &[]);
            for (part, step) in [(Part::Mute, Step::Muted), (Part::Station, Step::Station)] {
                let ask = async |guide: &mut Guide<'_, Answers<'_>>| guide.confirms(&step).await;
                guide.part(part, ask).await;
            }
            let expected = [(Part::Mute, first), (Part::Station, second)];
            assert_eq!(guide.parts, expected, "{answers:?}");
            assert_eq!(person.0.len(), 0, "{answers:?}: not all were asked for");
        }
    }
}
