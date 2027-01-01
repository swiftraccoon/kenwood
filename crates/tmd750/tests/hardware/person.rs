//! The guided test: somebody at the radio presses its keys and says what its
//! display shows. The program tells them what to do, step by step, and looks by
//! itself at whatever it can.
//!
//! `TMD750_PERSON` names the checks by their numbers, or is `all`. Without it,
//! nobody is asked and nothing changes:
//!
//! ```text
//! TMD750_PERSON=all TMD750_CARD=<folder> \
//!     TMD750_PORT=<port of the main unit> TMD750_BACKUPS=<folder> \
//!     cargo test -p kenwood-tmd750 --test hardware -- \
//!     --ignored --nocapture somebody_follows_the_steps
//! ```
//!
//! | Number | What is looked at | What it needs |
//! |---|---|---|
//! | 1 | lists and settings that the radio takes from its card | the files on the card |
//! | 2 | what the display shows after a change | |
//! | 3 | what only the keys can store | the microphone |
//! | 4 | a scan, DR mode, and D-STAR data mode | |
//! | 5 | a voice message | the microphone |
//! | 6 | calls through the computer | both USB cables, the microphone |
//!
//! Nothing goes on the air. TX Inhibit (Menu 110) is on, except in check 6:
//! with it, PTT does not call the computer. There, PTT on band A calls the
//! computer in place of transmitting, and band B is on a frequency on which no
//! TM-D750 transmits. The port of the main unit is the faster one, so take that
//! when both cables are connected.
//!
//! The files for check 1 are made before, by a test that needs nobody:
//!
//! ```text
//! TMD750_CARD=<new folder> TMD750_PORT=<port> TMD750_BACKUPS=<folder> \
//!     cargo test -p kenwood-tmd750 --test hardware -- \
//!     --ignored --nocapture the_files_for_the_card_are_made
//! ```
//!
//! Copy the folder `KENWOOD` from there to the card, in a card reader or with
//! Menu 980 on Mass Storage, eject the card, and put it back into the radio.
//! The lists in these files are those of the radio, with a line more.
//!
//! After each step: Enter for "it is done", `y` or `n` after a question, `r` to
//! begin this part again, `s` to leave it out, `q` or Ctrl-C to stop. Whatever
//! the answer, the radio gets back what it held, as after every other test.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use kenwood_tmd750::MemoryPart;
use kenwood_tmd750::radio::readiness::SystemControlHost;
use kenwood_tmd750::transport::Interface;
use tokio::signal::ctrl_c;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::time::Instant;

use crate::checks::one_call::regions_with;
use crate::checks::person::{Answer, PARTS, Person, Sitting, run};
use crate::checks::person_card::make_files;
use crate::checks::person_parts::Check;
use crate::checks::person_steps::{Kind, Step};
use crate::checks::{Failure, TestResult};
use crate::support::{LikeNew, connected, on_a_radio_like_new, other_usb_port, turn};

/// How the words of the steps are meant.
const INTRODUCTION: &str = "\
You sit at the radio, and this program says what to do there. It looks by \
itself at whatever it can, and asks you only for what it cannot see or hear.

- ENC is the big knob at the left. Turn it to mark a line, and press it to \
take that line.
- \"Menu 812\": press the key MENU, then 8, 1 and 2 on the microphone, or look \
for the number with ENC.
- The display names the keys around it. \"The key MARK\" is the one beside \
which it shows MARK at that moment. The key KEY changes the names of the lower \
keys: APRS, digital, GPS, radio.
- BACK goes back by one screen, and ESC leaves the menu or a list.
- To type a letter, press the key with it until it is there.
- Press PTT on the microphone only when a step says so.";

/// How wide a line on the terminal is.
const WIDTH: usize = 78;

/// After a longer time than this, a sound says that the next step has come.
const LONG: Duration = Duration::from_secs(5);

/// What comes from the terminal.
#[derive(Debug, PartialEq, Eq)]
enum Typed {
    Line(String),
    /// Ctrl-C, or the end of the input.
    Stop,
}

/// Whoever sits at the terminal.
struct Terminal {
    typed: UnboundedReceiver<Typed>,
    /// The time of the last answer.
    answered: Instant,
}

impl Terminal {
    /// Read what is typed from now on. Ctrl-C counts as an answer, so that the
    /// radio gets back what it held.
    fn new() -> Self {
        let (sender, typed) = unbounded_channel();
        let stop = sender.clone();
        // A read of the terminal cannot be given up, so it has its own thread, which
        // ends with the program.
        let _reader = std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                if sender.send(Typed::Line(line)).is_err() {
                    return;
                }
            }
            let _is_heard = sender.send(Typed::Stop).is_ok();
        });
        let _signals = tokio::spawn(async move {
            while ctrl_c().await.is_ok() && stop.send(Typed::Stop).is_ok() {
                println!(
                    "\nThis ends here. The radio gets back what it held, which can take \
                     some minutes. Leave it on."
                );
            }
        });
        Self {
            typed,
            answered: Instant::now(),
        }
    }
}

impl Person for Terminal {
    async fn answer(&mut self, step: &Step) -> Result<Answer, Failure> {
        // A key that was pressed before the question is no answer to it.
        while let Ok(typed) = self.typed.try_recv() {
            if typed == Typed::Stop {
                return Ok(Answer::Stop);
            }
        }
        if self.answered.elapsed() > LONG {
            print!("\x07");
        }
        println!("\n{}", wrapped(&step.to_string()));
        let kind = step.kind();
        loop {
            print!("{} > ", choices(kind));
            std::io::stdout().flush()?;
            let answer = match self.typed.recv().await {
                Some(Typed::Line(line)) => parse(kind, &line),
                Some(Typed::Stop) | None => Some(Answer::Stop),
            };
            if let Some(answer) = answer {
                self.answered = Instant::now();
                return Ok(answer);
            }
        }
    }
}

/// The answers to choose from.
const fn choices(kind: Kind) -> &'static str {
    match kind {
        Kind::Task => "Enter: done, r: again, s: leave out, q: stop",
        Kind::Remark => "Enter: go on, r: again, s: leave out, q: stop",
        Kind::Question => "y: yes, n: no, r: again, s: leave out, q: stop",
        Kind::Glance => "Enter: yes, n: no, r: again, s: leave out, q: stop",
    }
}

/// The answer that a line stands for, if it is one of the [`choices`].
fn parse(kind: Kind, line: &str) -> Option<Answer> {
    Some(match (kind, line.trim().to_ascii_lowercase().as_str()) {
        (Kind::Task | Kind::Remark | Kind::Glance, "")
        | (Kind::Question | Kind::Glance, "y" | "yes") => Answer::Yes,
        (Kind::Question | Kind::Glance, "n" | "no") => Answer::No,
        (_, "r") => Answer::Again,
        (_, "s") => Answer::Skip,
        (_, "q") => Answer::Stop,
        _ => return None,
    })
}

/// The checks with these numbers, such as `2 5`, or `all` of them.
fn checks_with(numbers: &str) -> Result<Vec<Check>, Failure> {
    if numbers.trim() == "all" {
        return Ok(Check::ALL.to_vec());
    }
    let mut checks = Vec::new();
    for number in numbers.split_whitespace() {
        let mut all = Check::ALL.into_iter();
        let check = all.find(|check| (*check as u8).to_string() == number);
        checks.push(check.ok_or_else(|| format!("the checks are 1 to 6, not {number}"))?);
    }
    checks.sort_unstable();
    checks.dedup();
    Ok(checks)
}

/// `text` in lines of at most [`WIDTH`] characters.
fn wrapped(text: &str) -> String {
    let mut lines = Vec::new();
    for paragraph in text.lines() {
        let mut line = String::new();
        for word in paragraph.split(' ') {
            if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > WIDTH {
                lines.push(std::mem::take(&mut line));
            } else if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        lines.push(line);
    }
    lines.join("\n")
}

#[tokio::test]
#[ignore = "changes a connected TM-D750 when TMD750_PERSON names checks, and asks somebody at it"]
async fn somebody_follows_the_steps() -> TestResult {
    let Ok(numbers) = std::env::var("TMD750_PERSON") else {
        println!("nobody was asked, because TMD750_PERSON is not set");
        return Ok(());
    };
    let checks = checks_with(&numbers)?;
    let card = std::env::var_os("TMD750_CARD").map(PathBuf::from);
    let profile = {
        let _turn = turn().await;
        let mut tm_d750 = connected()?;
        if checks.contains(&Check::Calls) && other_usb_port(&tm_d750)?.is_none() {
            return Err("check 6 needs both USB cables of the radio".into());
        }
        tm_d750.read_settings().await?.active_profile()
    };
    let mut parts = PARTS.to_vec();
    parts.push(MemoryPart::StartupPicture(profile));
    println!("\n{}", wrapped(INTRODUCTION));
    let mut terminal = Terminal::new();
    on_a_radio_like_new("person", &parts, async |like_new, findings| {
        let mut sitting = sitting(like_new, card.as_deref());
        let _left = run(&mut sitting, &checks, &mut terminal, findings).await;
        Ok(())
    })
    .await
}

/// The radio, with its port that the suite does not use.
fn sitting<'a>(
    like_new: &'a mut LikeNew,
    card: Option<&'a Path>,
) -> Sitting<'a, SystemControlHost> {
    let free_port = match like_new.tm_d750.endpoint().interface() {
        Some(Interface::Bluetooth) => Interface::MainUnitUsb,
        _ => Interface::Bluetooth,
    };
    Sitting::new(&mut like_new.tm_d750, &like_new.folder, card, free_port)
}

#[tokio::test]
#[ignore = "changes a connected TM-D750 when TMD750_CARD names a new folder"]
async fn the_files_for_the_card_are_made() -> TestResult {
    let Some(card) = std::env::var_os("TMD750_CARD").map(PathBuf::from) else {
        println!("no files were made, because TMD750_CARD is not set");
        return Ok(());
    };
    if card.exists() {
        println!("no files were made, because {} is there", card.display());
        return Ok(());
    }
    let own = {
        let _turn = turn().await;
        connected()?.read_memory(&regions_with(&[])).await?
    };
    on_a_radio_like_new("card", &PARTS, async |like_new, _findings| {
        make_files(&mut sitting(like_new, None), &own, &card).await?;
        println!("the files for the card are in {}", card.display());
        Ok(())
    })
    .await
}

#[test]
fn only_the_choices_are_answers() {
    for (kind, line, answer) in [
        (Kind::Task, "", Some(Answer::Yes)),
        (Kind::Task, "y", None),
        (Kind::Remark, "", Some(Answer::Yes)),
        (Kind::Question, "", None),
        (Kind::Question, " Y ", Some(Answer::Yes)),
        (Kind::Question, "n", Some(Answer::No)),
        (Kind::Glance, "", Some(Answer::Yes)),
        (Kind::Glance, "no", Some(Answer::No)),
        (Kind::Task, "n", None),
        (Kind::Question, "r", Some(Answer::Again)),
        (Kind::Task, "s", Some(Answer::Skip)),
        (Kind::Glance, "Q", Some(Answer::Stop)),
        (Kind::Task, "again", None),
    ] {
        assert_eq!(parse(kind, line), answer, "{kind:?} {line:?}");
    }
}

#[test]
fn checks_are_named_by_their_numbers() -> TestResult {
    assert_eq!(checks_with("all")?, Check::ALL);
    assert_eq!(checks_with(" 5 2 5")?, [Check::Display, Check::Voice]);
    assert!(checks_with("2 7").is_err(), "there is no check 7");
    Ok(())
}

#[test]
fn a_long_text_is_wrapped_between_its_words() {
    let text = wrapped(&format!("{}\n\nend", "four ".repeat(20).trim_end()));
    let widths: Vec<_> = text.lines().map(|line| line.chars().count()).collect();
    assert_eq!(widths, [74, 24, 0, 3], "{text}");
}
