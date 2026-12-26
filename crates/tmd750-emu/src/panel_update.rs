//! The main unit's side of an update of the operation panel.
//!
//! The panel has the update archive on its microSD card and writes its own
//! partitions, but only when the main unit asks for each step over the serial
//! line between the two. A [`MainUnit`] asks in its place, so that the panel's
//! own program can go through an update on images of its partitions. The
//! messages are those of firmware 1.02.
//!
//! [`MainUnit::archives`] asks what is on the card, and [`MainUnit::install`]
//! goes through the update with one of the archives.

use std::io;
use std::time::{Duration, Instant};

use crate::error::{EmuError, Result};
use crate::link::{Message, Receiver};

/// The part of the main unit that asks for the steps of an update.
const MAIN_UNIT: u16 = 0x030E;
/// The part of the panel that takes them.
const PANEL: u16 = 0x0281;
/// The kind of an answer is that of its request and this.
const ANSWER: u32 = 0x100;
/// Kind of the messages in which the panel tells how far a check is.
const CHECK_PROGRESS: u32 = 0x30E0_1B01;
/// How often a request is sent until it has an answer.
const TRIES: usize = 3;
/// Time for an answer.
const ANSWER_TIME: Duration = Duration::from_secs(20);
/// Time for the answer to a write request. The panel can read a whole partition
/// back before it.
const WRITE_TIME: Duration = Duration::from_secs(180);
/// Time without a message while the panel unpacks and checks an archive.
const CHECK_TIME: Duration = Duration::from_secs(600);
/// Longest piece of the main unit's firmware in one answer.
const PIECE_BYTES: usize = 240;
/// The stage after the last partition.
const LAST_STAGE: u8 = 7;
/// More write requests than an update needs. That to firmware 1.03 takes 49.
const MAX_WRITES: u32 = 1000;

/// A request of the main unit.
struct Step {
    kind: u32,
    /// Bytes of data in its answer.
    answer_bytes: usize,
    /// Time for the answer.
    time: Duration,
}

impl Step {
    const fn new(kind: u32, answer_bytes: usize, time: Duration) -> Self {
        Self {
            kind,
            answer_bytes,
            time,
        }
    }
}

const COUNT: Step = Step::new(0x30E0_0101, 4, ANSWER_TIME);
const DESCRIBE: Step = Step::new(0x30E0_0301, 60, ANSWER_TIME);
const CHECK: Step = Step::new(0x30E0_0601, 4, CHECK_TIME);
const HEADER: Step = Step::new(0x30E0_0901, 120, ANSWER_TIME);
const PIECE: Step = Step::new(0x30E0_0B01, PIECE_BYTES + 8, ANSWER_TIME);
const WRITE: Step = Step::new(0x30E0_0D01, 16, WRITE_TIME);
const SWITCH: Step = Step::new(0x30E0_0F01, 4, ANSWER_TIME);

/// The serial line to the program of the operation panel.
pub trait PanelLine {
    /// Send bytes to the panel.
    ///
    /// # Errors
    ///
    /// Returns the error of the line.
    fn send(&mut self, bytes: &[u8]) -> io::Result<()>;

    /// Wait for bytes of the panel until `deadline`. No bytes mean that the
    /// time is over.
    ///
    /// # Errors
    ///
    /// Returns the error of the line.
    fn receive(&mut self, deadline: Instant) -> io::Result<Vec<u8>>;
}

/// An update archive that the panel has found on its card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Archive {
    /// Its place among the archives that the panel can use.
    index: u8,
    name: String,
    /// Both versions as the panel tells them, with 12 bytes each.
    versions: [u8; 24],
}

impl Archive {
    /// The first 32 bytes of the file name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Version of the release, such as `V1.03.000`.
    #[must_use]
    pub fn version(&self) -> String {
        text(self.versions.get(..12))
    }

    /// Version of the main unit's firmware in the release.
    #[must_use]
    pub fn main_unit_version(&self) -> String {
        text(self.versions.get(12..))
    }
}

/// How an update ended.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Outcome {
    /// The panel has written all partitions, and starts from them the next
    /// time.
    Installed {
        /// The main unit's own firmware: the deck image, encrypted as it is in
        /// the archive.
        main_unit_firmware: Vec<u8>,
    },
    /// The panel refused the archive and wrote no partition but its workspace.
    Refused(Refusal),
    /// The panel stopped writing. It still starts from the side in use.
    NotWritten {
        /// 1 for the boot image, 2 for the root filesystem, 3 for the kernel,
        /// 4 for `data2`, 5 for `data3`, 6 for the quick-boot image.
        stage: u8,
        /// 1 if the partition reads back with other bytes, 2 if a write failed.
        status: u8,
    },
    /// All partitions are written, but the panel could not save from which side
    /// it starts.
    NotSwitched,
}

/// Why the panel refused an archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The file cannot be read, or is too short.
    Unreadable,
    /// The file cannot be unpacked: it is damaged, or the workspace is full.
    NotUnpacked,
    /// The release in it cannot be decrypted, or its signature is wrong.
    NotSigned,
}

/// A stand-in for the main unit at the serial line of the panel.
///
/// It sends a request up to three times, as the main unit does, and passes over
/// messages that do not belong to an update.
#[derive(Debug)]
pub struct MainUnit<L> {
    line: L,
    receiver: Receiver,
    sequence: u16,
}

impl<L: PanelLine> MainUnit<L> {
    /// A main unit at this line. It sends nothing yet.
    pub fn new(line: L) -> Self {
        Self {
            line,
            receiver: Receiver::default(),
            sequence: 0,
        }
    }

    /// The update archives on the card that the panel can use, in its order:
    /// by name, the last one first.
    ///
    /// # Errors
    ///
    /// Returns [`EmuError::NoAnswer`] when the panel does not answer, and
    /// [`EmuError::Stream`] when the line fails.
    pub fn archives(&mut self) -> Result<Vec<Archive>> {
        let answer = self.ask(&COUNT, &[0; 4], &any)?;
        let count = answer.first().copied().unwrap_or_default();
        let mut archives = Vec::new();
        for index in 0..count {
            let answer = self.ask(&DESCRIBE, &[index, count, 0, 0], &|answer| {
                answer.first() == Some(&index)
            })?;
            if answer.get(1) == Some(&1) {
                archives.push(Archive {
                    index: u8::try_from(archives.len()).unwrap_or(u8::MAX),
                    name: text(answer.get(4..36)),
                    versions: answer
                        .get(36..)
                        .and_then(<[u8]>::first_chunk)
                        .copied()
                        .unwrap_or_default(),
                });
            }
        }
        Ok(archives)
    }

    /// Let the panel install an archive: unpack and check it, hand over the
    /// main unit's firmware, write the partitions of the side that is not in
    /// use, and start from that side the next time.
    ///
    /// # Errors
    ///
    /// Returns [`EmuError::NoAnswer`] when the panel does not answer,
    /// [`EmuError::Stream`] when the line fails, and [`EmuError::InvalidInput`]
    /// for an answer that no update can have. The panel can have written a part
    /// of the update then.
    pub fn install(&mut self, archive: &Archive) -> Result<Outcome> {
        let index = [archive.index, 0, 0, 0];
        // The main unit asks for the header before and after the check.
        drop(self.ask(&HEADER, &index, &any)?);
        let check = [&index[..], &archive.versions].concat();
        let refusal = match *self.ask(&CHECK, &check, &any)? {
            [0, ..] => Some(Refusal::Unreadable),
            [_, 0, ..] => Some(Refusal::NotUnpacked),
            [_, _, 1, ..] => None,
            _ => Some(Refusal::NotSigned),
        };
        if let Some(refusal) = refusal {
            return Ok(Outcome::Refused(refusal));
        }
        drop(self.ask(&HEADER, &index, &any)?);
        let main_unit_firmware = self.take_main_unit_firmware()?;
        if let Some(failure) = self.write_partitions()? {
            return Ok(failure);
        }
        let switched = self.ask(&SWITCH, &[0; 4], &any)?;
        Ok(if switched.first() == Some(&1) {
            Outcome::Installed { main_unit_firmware }
        } else {
            Outcome::NotSwitched
        })
    }

    /// Ask for the main unit's firmware, piece by piece.
    fn take_main_unit_firmware(&mut self) -> Result<Vec<u8>> {
        let mut firmware = Vec::new();
        let (mut position, mut number) = (0_u32, 0_u16);
        loop {
            let request = [&position.to_le_bytes()[..], &number.to_le_bytes(), &[0; 2]].concat();
            let answer = self.ask(&PIECE, &request, &|answer| {
                half_word(answer, PIECE_BYTES + 2) == number
            })?;
            let length = half_word(&answer, PIECE_BYTES);
            let total = word(&answer, PIECE_BYTES + 4);
            let piece = answer
                .get(..usize::from(length))
                .filter(|piece| piece.len() <= PIECE_BYTES)
                .filter(|piece| !piece.is_empty() || total <= position)
                .ok_or_else(|| EmuError::InvalidInput {
                    reason: format!(
                        "the panel sent {length} bytes of the main unit's firmware at {position}"
                    ),
                })?;
            firmware.extend_from_slice(piece);
            position = position.saturating_add(length.into());
            if position >= total {
                return Ok(firmware);
            }
            number = number.wrapping_add(1);
        }
    }

    /// Let the panel write its partitions. A result is a failure.
    fn write_partitions(&mut self) -> Result<Option<Outcome>> {
        for number in 0..MAX_WRITES {
            let request = [[0; 4], number.to_le_bytes()].concat();
            let answer = self.ask(&WRITE, &request, &|answer| word(answer, 12) == number)?;
            match *answer {
                [1, LAST_STAGE, ..] => return Ok(None),
                [result, stage, status, ..] if result != 1 => {
                    return Ok(Some(Outcome::NotWritten { stage, status }));
                }
                _ => {}
            }
        }
        Err(EmuError::InvalidInput {
            reason: format!("the panel did not end after {MAX_WRITES} write requests"),
        })
    }

    /// Send a request and wait for its answer: one of the right length that
    /// `fits`.
    fn ask(&mut self, step: &Step, data: &[u8], fits: &dyn Fn(&[u8]) -> bool) -> Result<Vec<u8>> {
        for _ in 0..TRIES {
            self.sequence = self.sequence.wrapping_add(1);
            let request = Message::new(MAIN_UNIT, PANEL, step.kind, data);
            self.line.send(&request.to_bytes(self.sequence))?;
            if let Some(answer) = self.wait(step, fits)? {
                return Ok(answer);
            }
        }
        Err(EmuError::NoAnswer { request: step.kind })
    }

    fn wait(&mut self, step: &Step, fits: &dyn Fn(&[u8]) -> bool) -> Result<Option<Vec<u8>>> {
        let mut deadline = Instant::now() + step.time;
        loop {
            while let Some(message) = self.receiver.next_message() {
                if message.kind == step.kind + ANSWER
                    && message.data.len() == step.answer_bytes
                    && fits(&message.data)
                {
                    return Ok(Some(message.data));
                }
                if message.kind == CHECK_PROGRESS {
                    deadline = Instant::now() + step.time;
                }
            }
            let bytes = self.line.receive(deadline)?;
            if bytes.is_empty() {
                return Ok(None);
            }
            self.receiver.extend(&bytes);
        }
    }
}

/// For a request that has only one answer.
const fn any(_answer: &[u8]) -> bool {
    true
}

/// The number at an offset, or 0 behind the end.
fn word(data: &[u8], offset: usize) -> u32 {
    data.get(offset..)
        .and_then(<[u8]>::first_chunk)
        .map_or(0, |bytes| u32::from_le_bytes(*bytes))
}

/// The number of two bytes at an offset, or 0 behind the end.
fn half_word(data: &[u8], offset: usize) -> u16 {
    data.get(offset..)
        .and_then(<[u8]>::first_chunk)
        .map_or(0, |bytes| u16::from_le_bytes(*bytes))
}

/// A text without the zeros and spaces behind it.
fn text(field: Option<&[u8]>) -> String {
    String::from_utf8_lossy(field.unwrap_or_default())
        .trim_end_matches(['\0', ' '])
        .to_owned()
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    /// Kinds of the requests of a whole update, each once in a row.
    const STEPS: [u32; 8] = [
        0x30E0_0101,
        0x30E0_0301,
        0x30E0_0901,
        0x30E0_0601,
        0x30E0_0901,
        0x30E0_0B01,
        0x30E0_0D01,
        0x30E0_0F01,
    ];

    /// The main unit's firmware on the card: three pieces.
    fn firmware() -> Vec<u8> {
        (0..=u8::MAX).cycle().take(500).collect()
    }

    /// A panel with two files on its card, of which it can use the second one.
    struct Panel {
        receiver: Receiver,
        /// Messages that the main unit has not read yet.
        sent: VecDeque<Vec<u8>>,
        /// Kinds of all requests.
        requests: Vec<u32>,
        /// How many requests it does not answer.
        deaf: usize,
        /// The answer to the check.
        check: [u8; 4],
        /// Result, stage and status of the third write request.
        third_write: [u8; 3],
        /// The result of the last step.
        switched: u8,
    }

    impl Default for Panel {
        fn default() -> Self {
            Self {
                receiver: Receiver::default(),
                sent: VecDeque::new(),
                requests: Vec::new(),
                deaf: 0,
                check: [1, 1, 1, 0],
                third_write: [1, 3, 0],
                switched: 1,
            }
        }
    }

    impl Panel {
        fn say(&mut self, kind: u32, data: &[u8]) {
            let message = Message::new(PANEL, MAIN_UNIT, kind, data);
            self.sent.push_back(message.to_bytes(0));
        }

        fn write_answer(&self, number: u32) -> Vec<u8> {
            let stage = u8::try_from(number + 1).unwrap_or(u8::MAX);
            let start = if number == 2 {
                self.third_write
            } else {
                [1, stage, 0]
            };
            [&start[..], &[0; 9], &number.to_le_bytes()].concat()
        }

        fn answer(&mut self, request: &Message) {
            let data = &request.data;
            let answer = match request.kind {
                0x30E0_0101 => vec![2, 0, 0, 0],
                0x30E0_0301 => {
                    let index = data.first().copied().unwrap_or_default();
                    let mut answer = vec![index, index, 0, 0];
                    answer.extend(b"update.zip");
                    answer.resize(36, 0);
                    answer.extend(b"V1.03.000   V1.02.000   ");
                    answer
                }
                0x30E0_0601 => {
                    self.say(CHECK_PROGRESS, &[1, 0, 0, 0]);
                    self.check.to_vec()
                }
                0x30E0_0901 => vec![0; 120],
                0x30E0_0B01 => {
                    let position = usize::try_from(word(data, 0)).unwrap_or(usize::MAX);
                    let mut answer = firmware().split_off(position.min(500));
                    answer.truncate(240);
                    let length = u16::try_from(answer.len()).unwrap_or(u16::MAX);
                    answer.resize(240, 0xEE);
                    answer.extend(length.to_le_bytes());
                    answer.extend(half_word(data, 4).to_le_bytes());
                    answer.extend(500_u32.to_le_bytes());
                    answer
                }
                0x30E0_0D01 => {
                    let number = word(data, 4);
                    // A late answer to another request, which says failed.
                    let late = [&[0; 12][..], &(number + 1).to_le_bytes()].concat();
                    self.say(0x30E0_0E01, &late);
                    self.write_answer(number)
                }
                0x30E0_0F01 => vec![self.switched, 0xAA, 0xAA, 0],
                _ => return,
            };
            self.say(request.kind + 0x100, &answer);
        }
    }

    impl PanelLine for Panel {
        fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.receiver.extend(bytes);
            while let Some(request) = self.receiver.next_message() {
                self.requests.push(request.kind);
                if self.deaf == 0 {
                    self.answer(&request);
                } else {
                    self.deaf -= 1;
                }
            }
            Ok(())
        }

        fn receive(&mut self, _deadline: Instant) -> io::Result<Vec<u8>> {
            Ok(self.sent.pop_front().unwrap_or_default())
        }
    }

    /// The outcome with this panel, and the kinds of the requests without
    /// repeats.
    fn update(panel: Panel) -> Result<(Outcome, Vec<u32>)> {
        let mut unit = MainUnit::new(panel);
        let archives = unit.archives()?;
        let archive = archives.first().ok_or(EmuError::Unsupported {
            feature: "a card without an archive",
        })?;
        let outcome = unit.install(archive)?;
        let mut requests = unit.line.requests;
        requests.dedup();
        Ok((outcome, requests))
    }

    #[test]
    fn an_update_goes_through_its_steps_in_order() -> TestResult {
        let (outcome, requests) = update(Panel::default())?;
        let main_unit_firmware = firmware();
        assert_eq!(
            outcome,
            Outcome::Installed { main_unit_firmware },
            "installed, with the firmware of the main unit"
        );
        assert_eq!(requests, STEPS, "the steps");
        Ok(())
    }

    #[test]
    fn only_archives_that_the_panel_can_use_are_listed() -> TestResult {
        let archives = MainUnit::new(Panel::default()).archives()?;
        let [archive] = archives.as_slice() else {
            return Err(format!("another number of archives: {archives:?}").into());
        };
        assert_eq!(archive.index, 0, "counted among those that it can use");
        assert_eq!(archive.name(), "update.zip", "name");
        assert_eq!(archive.version(), "V1.03.000", "version");
        assert_eq!(archive.main_unit_version(), "V1.02.000", "main unit");
        Ok(())
    }

    #[test]
    fn nothing_is_written_after_a_failed_check() -> TestResult {
        for (check, refusal) in [
            ([0, 0, 0, 0], Refusal::Unreadable),
            ([1, 0, 0, 0], Refusal::NotUnpacked),
            ([1, 1, 0, 0], Refusal::NotSigned),
        ] {
            let (outcome, requests) = update(Panel {
                check,
                ..Panel::default()
            })?;
            assert_eq!(outcome, Outcome::Refused(refusal), "{check:?}");
            assert_eq!(Some(&requests[..]), STEPS.get(..4), "{check:?}: the steps");
        }
        Ok(())
    }

    #[test]
    fn the_panel_keeps_its_side_after_a_failed_write() -> TestResult {
        let (outcome, requests) = update(Panel {
            third_write: [0, 2, 1],
            ..Panel::default()
        })?;
        let expected = Outcome::NotWritten {
            stage: 2,
            status: 1,
        };
        assert_eq!(outcome, expected, "stage and status");
        assert_eq!(Some(&requests[..]), STEPS.get(..7), "no switch");

        let (outcome, _requests) = update(Panel {
            switched: 0,
            ..Panel::default()
        })?;
        assert_eq!(outcome, Outcome::NotSwitched, "a failed switch");
        Ok(())
    }

    #[test]
    fn a_request_is_sent_three_times() -> TestResult {
        let deaf = |deaf| Panel {
            deaf,
            ..Panel::default()
        };
        let mut unit = MainUnit::new(deaf(2));
        assert_eq!(unit.archives()?.len(), 1, "an answer to the third one");
        let result = MainUnit::new(deaf(3)).archives();
        assert!(
            matches!(
                result,
                Err(EmuError::NoAnswer {
                    request: 0x30E0_0101
                })
            ),
            "no answer: {result:?}"
        );
        Ok(())
    }
}
