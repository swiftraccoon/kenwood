//! A stand-in for the memory card of the operation panel: the files on the
//! card, and the part of the panel that lists, reads and writes them for the
//! main unit.

use std::collections::BTreeMap;
use std::fmt;

use crate::error::{EmuError, Result};
use crate::link::Message;

/// The part of the panel that has the slot, as the messages name it.
pub(super) const PART: u16 = 0x90;
/// The part of the main unit that uses the card.
const UNIT_PART: u16 = 0x10;

/// What the main unit asks for. It reads and writes pieces of up to 128 bytes.
mod from_unit {
    /// The files on the card. It asks once, soon after its start.
    pub(super) const FILES: u32 = 0x0101_3301;
    pub(super) const READ_HEADER: u32 = 0x0101_0601;
    pub(super) const WRITE_SETTINGS: u32 = 0x0101_0701;
    pub(super) const READ_SETTINGS: u32 = 0x0101_0901;
    pub(super) const WRITE_REPEATERS: u32 = 0x0101_0B01;
    pub(super) const READ_REPEATERS: u32 = 0x0101_0C01;
    pub(super) const WRITE_CALLSIGNS: u32 = 0x0101_0D01;
    pub(super) const READ_CALLSIGNS: u32 = 0x0101_0E01;
    pub(super) const WRITE_HOTSPOTS: u32 = 0x0101_0F01;
    pub(super) const READ_HOTSPOTS: u32 = 0x0101_1001;
}

/// From the number of a request that reads or writes to that of its answer.
const ANSWER: u32 = 2;

/// What the panel reports.
mod to_unit {
    /// The state of the slot.
    pub(super) const SLOT: u32 = 0x0101_4102;
    /// A file on the card, with the number of files of its kind.
    pub(super) const FILE: u32 = 0x0101_4302;
    /// A file that the main unit has begun.
    pub(super) const NEW_FILE: u32 = 0x0101_4402;
}

/// States of the slot.
mod slot {
    pub(super) const EMPTY: u8 = 0;
    /// There is a card. The panel looks for its files.
    pub(super) const HAS_CARD: u8 = 1;
    /// The panel has reported the files.
    pub(super) const READY: u8 = 2;
}

/// How a request went, as the first byte of its answer tells.
mod outcome {
    pub(super) const DONE: u8 = 0;
    /// There is no such file, or no such place in it.
    pub(super) const FAILED: u8 = 1;
    /// The list goes on without the end of a line.
    pub(super) const NO_LINE_END: u8 = 2;
    /// There is no room for the name of another file.
    pub(super) const TOO_MANY_FILES: u8 = 5;
    pub(super) const END_OF_FILE: u8 = 7;
}

/// Bytes of a message that reads.
const READ_BYTES: usize = 24;
/// Bytes of a message that writes, before its piece.
const WRITE_BYTES: usize = 124;
/// Those of them that come back in the answer.
const WRITE_ECHO_BYTES: usize = 116;
/// Bytes of a piece in an answer.
const PIECE_BYTES: usize = 128;
/// Longest name of a file.
const NAME_BYTES: usize = 100;
/// Room for a line of a list. The main unit asks for no longer one.
const LINE_BYTES: usize = 512;
/// Most files of a kind for which the panel and the main unit have room.
const MOST_FILES: usize = 255;
/// The index in a message that writes a file which is not on the card yet.
const NO_INDEX: usize = 0xFFFF;

/// A microSD card for the slot of the operation panel: files with their paths.
///
/// [`EmulatedRadio::insert_card`](super::EmulatedRadio::insert_card) puts it
/// in. The radio finds the files that are directly in one of these folders of
/// `KENWOOD/TM-D750/SETTINGS`:
///
/// | Folder | What is in the files | Ending | Export | Import |
/// | --- | --- | --- | --- | --- |
/// | `DATA` | all settings, channels and lists | `.d750` | Menu 800 | Menu 810 |
/// | `RPT_LIST` | repeaters for DR mode | `.tsv` | Menu 802 | Menu 812 |
/// | `CALLSIGN_LIST` | callsigns | `.tsv` | Menu 803 | Menu 813 |
/// | `HOTSPOT_LIST` | hotspots | `.tsv` | Menu 804 | Menu 814 |
///
/// Of each folder it takes 255 names, each with at most 100 bytes and with the
/// ending in lower case. The other files of a real card are of no use here.
///
/// ```
/// use tmd750_emu::radio::MemoryCard;
///
/// let mut card = MemoryCard::new();
/// card.write("KENWOOD/TM-D750/SETTINGS/DATA/BACKUP.d750", b"TM-D750")?;
/// for (path, bytes) in card.files() {
///     println!("{path}: {} bytes", bytes.len());
/// }
/// # Ok::<(), tmd750_emu::EmuError>(())
/// ```
///
/// A file can hold callsigns, positions and passwords. The `Debug` output shows
/// the paths and the lengths only.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct MemoryCard {
    files: BTreeMap<String, Vec<u8>>,
}

impl MemoryCard {
    /// An empty card.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Write a file, in place of one with the same path.
    ///
    /// The path begins at the root of the card and has `/` between its parts.
    /// Upper and lower case are different here, which they are not on a real card.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidCardPath`] when a part of the path is empty, `.`
    /// or `..`, or has a control character or one of `\ : * ? " < > |`.
    pub fn write(&mut self, path: &str, bytes: impl Into<Vec<u8>>) -> Result<()> {
        let is_name = |part: &str| {
            let is_refused = |sign: char| sign.is_control() || r#"\:*?"<>|"#.contains(sign);
            !matches!(part, "" | "." | "..") && !part.contains(is_refused)
        };
        if !path.split('/').all(is_name) {
            return Err(EmuError::InvalidCardPath {
                path: path.to_owned(),
            });
        }
        let _old = self.files.insert(path.to_owned(), bytes.into());
        Ok(())
    }

    /// The bytes of a file, if it is there.
    #[must_use]
    pub fn read(&self, path: &str) -> Option<&[u8]> {
        self.files.get(path).map(Vec::as_slice)
    }

    /// Delete a file. Gives its bytes if it was there.
    pub fn remove(&mut self, path: &str) -> Option<Vec<u8>> {
        self.files.remove(path)
    }

    /// The path and the bytes of every file, in the order of the paths.
    pub fn files(&self) -> impl Iterator<Item = (&str, &[u8])> {
        let files = self.files.iter();
        files.map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
    }
}

impl fmt::Debug for MemoryCard {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let lengths = self.files().map(|(path, bytes)| (path, bytes.len()));
        formatter.debug_map().entries(lengths).finish()
    }
}

/// A kind of files that the main unit uses.
#[derive(Debug, Clone, Copy)]
enum Kind {
    Settings,
    Repeaters,
    Callsigns,
    Hotspots,
}

impl Kind {
    /// Every kind, in the order in which the panel reports the files.
    const ALL: [Self; 4] = [
        Self::Settings,
        Self::Repeaters,
        Self::Callsigns,
        Self::Hotspots,
    ];

    /// The number of the kind in the messages.
    const fn number(self) -> u8 {
        match self {
            Self::Settings => 2,
            Self::Repeaters => 3,
            Self::Callsigns => 4,
            Self::Hotspots => 9,
        }
    }

    /// The folder of the files, and how their names end.
    const fn folder(self) -> (&'static str, &'static str) {
        match self {
            Self::Settings => ("KENWOOD/TM-D750/SETTINGS/DATA", ".d750"),
            Self::Repeaters => ("KENWOOD/TM-D750/SETTINGS/RPT_LIST", ".tsv"),
            Self::Callsigns => ("KENWOOD/TM-D750/SETTINGS/CALLSIGN_LIST", ".tsv"),
            Self::Hotspots => ("KENWOOD/TM-D750/SETTINGS/HOTSPOT_LIST", ".tsv"),
        }
    }

    /// The name of the file with this path, if it is one of this kind.
    fn name(self, path: &str) -> Option<&str> {
        let (folder, ending) = self.folder();
        let name = path.strip_prefix(folder)?.strip_prefix('/')?;
        let stem = name.strip_suffix(ending)?;
        let is_listed = !stem.is_empty() && !stem.contains('/') && name.len() <= NAME_BYTES;
        is_listed.then_some(name)
    }

    /// The path for a new file. The panel puts a number behind a name that is
    /// taken.
    fn new_path(self, stem: &str, card: &MemoryCard) -> String {
        let (folder, ending) = self.folder();
        let mut path = format!("{folder}/{stem}{ending}");
        let mut number = 0;
        while card.read(&path).is_some() {
            number += 1;
            path = format!("{folder}/{stem}({number}){ending}");
        }
        path
    }
}

/// Where the main unit wants a region to be.
enum Target<'a> {
    /// At the start of a new file, whose name has no ending yet.
    NewFile(&'a str),
    /// At the start of the file with this index, in place of all that it holds.
    OldFile(usize),
    /// Behind the region that was written last.
    End,
}

/// What the panel remembers about the files of a kind.
#[derive(Default)]
struct Folder {
    /// Their paths. The main unit names a file by its index here.
    paths: Vec<String>,
    /// The file that the main unit writes.
    written: Option<String>,
    /// What has arrived of the region that it writes.
    region: Vec<u8>,
    /// Where the next line begins in the list that it reads.
    place: usize,
    /// The last line, a zero, and what came behind it or was there before.
    line: Vec<u8>,
}

impl Folder {
    /// The file with this index.
    fn file<'card>(&self, index: usize, card: Option<&'card MemoryCard>) -> Option<&'card [u8]> {
        card?.read(self.paths.get(index)?)
    }

    /// Write the region that has arrived. Gives the report of a new file, or how
    /// it went wrong.
    fn store(
        &mut self,
        kind: Kind,
        target: &Target<'_>,
        card: Option<&mut MemoryCard>,
    ) -> Result<Option<Message>, u8> {
        let region = std::mem::take(&mut self.region);
        let card = card.ok_or(outcome::FAILED)?;
        let path = match *target {
            Target::End => {
                let path = self.written.as_ref().ok_or(outcome::FAILED)?;
                let file = card.files.get_mut(path).ok_or(outcome::FAILED)?;
                file.extend(region);
                return Ok(None);
            }
            Target::OldFile(index) => self.paths.get(index).ok_or(outcome::FAILED)?.clone(),
            Target::NewFile(_) if self.paths.len() >= MOST_FILES => {
                return Err(outcome::TOO_MANY_FILES);
            }
            Target::NewFile(stem) => kind.new_path(stem, card),
        };
        let size = region.len();
        card.write(&path, region)
            .map_err(|_invalid| outcome::FAILED)?;
        self.written = Some(path.clone());
        if matches!(target, Target::OldFile(_)) {
            return Ok(None);
        }
        let name = path.rsplit('/').next().unwrap_or_default();
        let data = [
            &[kind.number(), 0][..],
            &short(self.paths.len()),
            &field::<NAME_BYTES>(name.as_bytes()),
            &[0; 4],
            &long(size),
        ];
        let report = report(to_unit::NEW_FILE, &data.concat());
        self.paths.push(path);
        Ok(Some(report))
    }

    /// Read the next line of a list, as the panel does it. It fills its room for a
    /// line from the file, looks for the first line end there, and puts a zero
    /// behind that. What the file does not fill stays as it was, so a last line
    /// without an end gets that of an older one.
    fn next_line(&mut self, file: &[u8], is_wide: bool) -> u8 {
        self.line.resize(LINE_BYTES, 0);
        let rest = file.get(self.place..).unwrap_or_default();
        if rest.is_empty() {
            return outcome::END_OF_FILE;
        }
        // The last byte always stays zero.
        for (old, new) in self.line.iter_mut().take(LINE_BYTES - 1).zip(rest) {
            *old = *new;
        }
        let (text, line_end): (_, &[u8]) = if is_wide {
            (self.line.as_slice(), b"\r\0\n\0")
        } else {
            let text = self.line.split(|byte| *byte == 0).next();
            (text.unwrap_or_default(), b"\r\n")
        };
        let mut places = text.windows(line_end.len());
        let Some(start) = places.position(|bytes| bytes == line_end) else {
            return outcome::NO_LINE_END;
        };
        let end = start + line_end.len();
        let zero = self.line.iter_mut().skip(end).take(line_end.len() / 2);
        zero.for_each(|byte| *byte = 0);
        self.place += end;
        outcome::DONE
    }
}

/// The folders for all kinds of files.
#[derive(Default)]
struct Folders {
    settings: Folder,
    repeaters: Folder,
    callsigns: Folder,
    hotspots: Folder,
}

impl Folders {
    const fn of(&mut self, kind: Kind) -> &mut Folder {
        match kind {
            Kind::Settings => &mut self.settings,
            Kind::Repeaters => &mut self.repeaters,
            Kind::Callsigns => &mut self.callsigns,
            Kind::Hotspots => &mut self.hotspots,
        }
    }
}

/// The slot of the operation panel.
#[derive(Default)]
pub(super) struct CardSlot {
    card: Option<MemoryCard>,
    /// The main unit has asked for the files since its start. The panel reports
    /// nothing before that.
    is_asked: bool,
    folders: Folders,
}

impl fmt::Debug for CardSlot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CardSlot")
            .field("card", &self.card)
            .finish_non_exhaustive()
    }
}

impl CardSlot {
    /// Put a card in, in place of one that is there. Gives what the panel reports.
    pub(super) fn insert(&mut self, card: MemoryCard) -> Vec<Message> {
        let (_old, mut reports) = self.take();
        self.card = Some(card);
        if self.is_asked {
            reports.push(slot_report(slot::HAS_CARD));
            reports.extend(self.files());
        }
        reports
    }

    /// Take the card out. Gives what the panel reports.
    pub(super) fn take(&mut self) -> (Option<MemoryCard>, Vec<Message>) {
        let card = self.card.take();
        let is_reported = self.is_asked && card.is_some();
        let report = is_reported.then(|| slot_report(slot::EMPTY));
        (card, report.into_iter().collect())
    }

    /// The card, with all that the main unit has written so far.
    pub(super) const fn card(&self) -> Option<&MemoryCard> {
        self.card.as_ref()
    }

    /// Note that the main unit starts again. The card stays where it is.
    pub(super) const fn count_start(&mut self) {
        self.is_asked = false;
    }

    /// Do what a message asks for. Gives the answer, after the report of a new
    /// file.
    pub(super) fn answer(&mut self, message: &Message) -> Vec<Message> {
        let data = message.data.as_slice();
        let mut reports = Vec::new();
        let answer = match message.kind {
            from_unit::FILES => {
                self.is_asked = true;
                return self.files();
            }
            from_unit::READ_HEADER | from_unit::READ_SETTINGS => self.read_region(data),
            from_unit::READ_REPEATERS => self.read_line(Kind::Repeaters, data),
            from_unit::READ_CALLSIGNS => self.read_line(Kind::Callsigns, data),
            from_unit::READ_HOTSPOTS => self.read_line(Kind::Hotspots, data),
            from_unit::WRITE_SETTINGS => self.write(Kind::Settings, data, &mut reports),
            from_unit::WRITE_REPEATERS => self.write(Kind::Repeaters, data, &mut reports),
            from_unit::WRITE_CALLSIGNS => self.write(Kind::Callsigns, data, &mut reports),
            from_unit::WRITE_HOTSPOTS => self.write(Kind::Hotspots, data, &mut reports),
            _ => None,
        };
        reports.extend(answer.map(|data| report(message.kind + ANSWER, &data)));
        reports
    }

    /// The report of each file, and that the card can be used. An empty slot has
    /// nothing to report.
    fn files(&mut self) -> Vec<Message> {
        let Some(card) = &self.card else {
            return Vec::new();
        };
        let mut reports = Vec::new();
        for kind in Kind::ALL {
            let is_listed = |(path, _bytes): &(&str, &[u8])| kind.name(path).is_some();
            let files: Vec<_> = card.files().filter(is_listed).take(MOST_FILES).collect();
            for (index, (path, bytes)) in files.iter().enumerate() {
                let name = kind.name(path).unwrap_or_default();
                let data = [
                    &[1, kind.number()][..],
                    &short(files.len()),
                    &field::<NAME_BYTES>(name.as_bytes()),
                    &[0; 2],
                    &short(index),
                    &long(bytes.len()),
                ];
                reports.push(report(to_unit::FILE, &data.concat()));
            }
            let paths = files.iter().map(|(path, _bytes)| (*path).to_owned());
            self.folders.of(kind).paths = paths.collect();
        }
        reports.push(slot_report(slot::READY));
        reports
    }

    /// Read a piece of a region of a settings file. The panel reads the whole
    /// region at first, so a file that ends within it gives no piece at all.
    fn read_region(&mut self, data: &[u8]) -> Option<Vec<u8>> {
        let request: &[u8; READ_BYTES] = data.first_chunk()?;
        let [_, _, i0, i1, rest @ ..] = request;
        let [place, _address, length, start, piece_length] = numbers(rest)?;
        let folder = self.folders.of(Kind::Settings);
        let file = folder.file(index([*i0, *i1]), self.card.as_ref());
        let region = file.and_then(|file| file.get(place..)?.get(..length));
        let piece = region.and_then(|region| region.get(start..)?.get(..piece_length));
        let outcome = if piece.is_some() {
            outcome::DONE
        } else {
            outcome::FAILED
        };
        let piece = field::<PIECE_BYTES>(piece.unwrap_or_default());
        Some([&[outcome, 0, 0, 0][..], request, &piece].concat())
    }

    /// Read a piece of the next line of a list. The first piece makes the panel
    /// look for the line.
    fn read_line(&mut self, kind: Kind, data: &[u8]) -> Option<Vec<u8>> {
        let request: &[u8; READ_BYTES] = data.first_chunk()?;
        let [a0, a1, _, _, echo @ ..] = request;
        let [i0, i1, is_wide, is_from_the_top, rest @ ..] = echo;
        let [_address, _longest, start, piece_length] = numbers(rest)?;
        let folder = self.folders.of(kind);
        let outcome = match folder.file(index([*i0, *i1]), self.card.as_ref()) {
            None => outcome::FAILED,
            Some(_) if start > 0 => outcome::DONE,
            Some(file) => {
                if *is_from_the_top == 1 {
                    folder.place = 0;
                }
                folder.next_line(file, *is_wide == 1)
            }
        };
        let piece = folder.line.get(start..).unwrap_or_default();
        let piece = piece.get(..piece_length).unwrap_or(piece);
        let piece = field::<PIECE_BYTES>(piece);
        Some([&[outcome, 0, *a0, *a1][..], echo, &piece].concat())
    }

    /// Take a piece of a region, and write the region when it is there as a whole.
    fn write(&mut self, kind: Kind, data: &[u8], reports: &mut Vec<Message>) -> Option<Vec<u8>> {
        let (request, piece) = data.split_first_chunk::<WRITE_BYTES>()?;
        let echo: &[u8; WRITE_ECHO_BYTES] = request.first_chunk()?;
        let ([_, _, is_first, _], rest) = request.split_first_chunk()?;
        let (name, rest) = rest.split_first_chunk::<NAME_BYTES>()?;
        let ([_, _, i0, i1], rest) = rest.split_first_chunk()?;
        let [_address, length, start, piece_length] = numbers(rest)?;
        let name = String::from_utf8_lossy(name.split(|byte| *byte == 0).next()?);
        let target = match index([*i0, *i1]) {
            _ if *is_first != 1 => Target::End,
            NO_INDEX => Target::NewFile(&name),
            index => Target::OldFile(index),
        };

        let folder = self.folders.of(kind);
        if start == 0 {
            folder.region.clear();
        }
        let is_next = folder.region.len() == start;
        folder.region.extend(piece.iter().take(piece_length));
        let end = folder.region.len();
        let result = if !is_next {
            Err(outcome::FAILED)
        } else if end < length {
            Ok(None)
        } else {
            folder.store(kind, &target, self.card.as_mut())
        };
        let outcome = match result {
            Ok(report) => {
                reports.extend(report);
                outcome::DONE
            }
            Err(outcome) => outcome,
        };
        Some([&[outcome, 0, 0, 0][..], echo, &long(end)].concat())
    }
}

/// A message of the panel about the card.
fn report(kind: u32, data: &[u8]) -> Message {
    Message::new(PART, UNIT_PART, kind, data)
}

fn slot_report(state: u8) -> Message {
    report(to_unit::SLOT, &[state, 0, 0, 0])
}

/// The index of a file in a message.
fn index(bytes: [u8; 2]) -> usize {
    usize::from(u16::from_le_bytes(bytes))
}

/// The numbers of four bytes with which a part of a message begins.
fn numbers<const COUNT: usize>(bytes: &[u8]) -> Option<[usize; COUNT]> {
    let (numbers, _rest) = bytes.as_chunks();
    let number = |bytes| usize::try_from(u32::from_le_bytes(bytes)).unwrap_or(usize::MAX);
    numbers.first_chunk().map(|numbers| numbers.map(number))
}

/// A number of files or an index, for a message.
fn short(number: usize) -> [u8; 2] {
    u16::try_from(number).unwrap_or(u16::MAX).to_le_bytes()
}

/// A length, for a message.
fn long(number: usize) -> [u8; 4] {
    u32::try_from(number).unwrap_or(u32::MAX).to_le_bytes()
}

/// A field of a message with these bytes and zeros behind them.
fn field<const LENGTH: usize>(bytes: &[u8]) -> [u8; LENGTH] {
    let mut field = [0; LENGTH];
    for (place, byte) in field.iter_mut().zip(bytes) {
        *place = *byte;
    }
    field
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use kenwood_transport::Transport;

    use super::*;
    use crate::radio::test_image::{ANSWERING, release};
    use crate::radio::{EmulatedRadio, Port};

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    const DATA: &str = "KENWOOD/TM-D750/SETTINGS/DATA";
    const CALLSIGNS: &str = "KENWOOD/TM-D750/SETTINGS/CALLSIGN_LIST";

    /// A slot with these files, whose main unit has asked for them.
    fn slot_with(files: &[(&str, &[u8])]) -> Result<CardSlot> {
        let mut card = MemoryCard::new();
        for (path, bytes) in files {
            card.write(path, *bytes)?;
        }
        let mut slot = CardSlot::default();
        assert_eq!(slot.insert(card), [], "nobody has asked yet");
        let _files = slot.answer(&request(from_unit::FILES, &[]));
        Ok(slot)
    }

    fn request(kind: u32, data: &[u8]) -> Message {
        Message::new(UNIT_PART, PART, kind, data)
    }

    /// The bytes of a file on the card in the slot.
    fn read<'slot>(slot: &'slot CardSlot, path: &str) -> Option<&'slot [u8]> {
        slot.card()?.read(path)
    }

    /// What the messages are about, and their data.
    fn contents(messages: &[Message]) -> Vec<(u32, &[u8])> {
        let messages = messages.iter();
        messages
            .map(|message| (message.kind, message.data.as_slice()))
            .collect()
    }

    /// The kind, count, name, index and size in the report of a file.
    fn reported(message: &Message) -> Option<(u8, u16, String, u16, u32)> {
        let ([1, kind, c0, c1], rest) = message.data.split_first_chunk()? else {
            return None;
        };
        let (name, rest) = rest.split_first_chunk::<100>()?;
        let ([0, 0, i0, i1], size) = rest.split_first_chunk()? else {
            return None;
        };
        let name = name.split(|byte| *byte == 0).next()?;
        Some((
            *kind,
            u16::from_le_bytes([*c0, *c1]),
            String::from_utf8_lossy(name).into_owned(),
            u16::from_le_bytes([*i0, *i1]),
            u32::from_le_bytes(size.try_into().ok()?),
        ))
    }

    #[test]
    fn a_card_takes_paths_that_a_file_can_have() -> TestResult {
        let mut card = MemoryCard::new();
        for path in [
            "", "/A.tsv", "A/", "A//B", "A/../B", ".", "A\\B", "A\n", "C:",
        ] {
            let refused = card.write(path, b"");
            assert!(
                matches!(&refused, Err(EmuError::InvalidCardPath { path: named }) if named == path),
                "{path:?}: {refused:?}"
            );
        }
        card.write("B.tsv", b"old")?;
        card.write("B.tsv", b"secret")?;
        card.write("A/Ü (1).tsv", b"")?;
        let paths: Vec<_> = card.files().map(|(path, _bytes)| path).collect();
        assert_eq!(paths, ["A/Ü (1).tsv", "B.tsv"], "by their paths");
        let shown = format!("{card:?}");
        assert_eq!(shown, r#"{"A/Ü (1).tsv": 0, "B.tsv": 6}"#, "no contents");
        assert_eq!(card.remove("B.tsv").as_deref(), Some(&b"secret"[..]));
        assert_eq!(card.read("B.tsv"), None, "it is gone");
        Ok(())
    }

    #[test]
    fn a_unit_that_asks_gets_the_files_of_each_kind() -> TestResult {
        let too_long = format!("{DATA}/{}.d750", "x".repeat(96));
        let mut slot = slot_with(&[
            (&format!("{CALLSIGNS}/a.tsv"), b"123"),
            (&format!("{DATA}/b.d750"), b"12"),
            (&format!("{DATA}/B.d750"), b""),
            // The radio lists none of these.
            (&format!("{DATA}/c.D750"), b""),
            (&format!("{DATA}/.d750"), b""),
            (&format!("{DATA}/old/d.d750"), b""),
            (&format!("{DATA}/e.tsv"), b""),
            (&too_long, b""),
            ("e.d750", b""),
        ])?;
        let answer = slot.answer(&request(from_unit::FILES, &[]));
        let [first, second, third, ready] = answer.as_slice() else {
            return Err(format!("{answer:?}").into());
        };
        let files = [first, second, third].map(reported);
        assert_eq!(
            files,
            [
                Some((2, 2, "B.d750".to_owned(), 0, 0)),
                Some((2, 2, "b.d750".to_owned(), 1, 2)),
                Some((4, 1, "a.tsv".to_owned(), 0, 3)),
            ],
            "upper case comes first"
        );
        assert_eq!(first.data.len(), 112, "the length of a report");
        assert_eq!((first.source, first.destination), (PART, UNIT_PART));
        assert_eq!(
            contents(&answer).last(),
            Some(&(0x0101_4102, &[2, 0, 0, 0][..]))
        );
        assert_eq!(ready.data.first(), Some(&slot::READY), "after the files");
        Ok(())
    }

    #[test]
    fn a_card_is_reported_when_it_comes_and_goes() {
        let mut slot = CardSlot::default();
        assert_eq!(slot.answer(&request(from_unit::FILES, &[])), [], "no card");
        let states = |messages: &[Message]| -> Vec<Option<u8>> {
            let states = messages.iter().map(|message| message.data.first().copied());
            states.collect()
        };
        let empty = MemoryCard::new;
        assert_eq!(states(&slot.insert(empty())), [Some(1), Some(2)]);
        let swapped = slot.insert(empty());
        assert_eq!(
            states(&swapped),
            [Some(0), Some(1), Some(2)],
            "another card"
        );
        slot.count_start();
        let (card, reports) = slot.take();
        assert_eq!((card, reports), (Some(empty()), vec![]), "nobody has asked");
        assert_eq!(slot.insert(empty()), [], "the unit is starting");
        let answer = slot.answer(&request(from_unit::FILES, &[]));
        assert_eq!(states(&answer), [Some(2)], "now it has asked");
        let (_card, reports) = slot.take();
        assert_eq!(states(&reports), [Some(0)], "taken out");
        assert_eq!(slot.take(), (None, vec![]), "there is no card");
    }

    /// Read a piece of a region: the index of the file, where the region begins in
    /// it, its length, where the piece begins, and its length.
    fn region(slot: &mut CardSlot, index: u16, region: [u32; 4]) -> Option<(u8, Vec<u8>)> {
        let [place, length, start, piece_length] = region;
        let numbers = [place, 0xC234_5678, length, start, piece_length].map(u32::to_le_bytes);
        let data = [&[0, 0][..], &index.to_le_bytes(), numbers.as_flattened()].concat();
        let kind = if place == 0 {
            from_unit::READ_HEADER
        } else {
            from_unit::READ_SETTINGS
        };
        let answers = slot.answer(&request(kind, &data));
        let [answer] = answers.as_slice() else {
            return None;
        };
        let ([outcome, 0, 0, 0], rest) = answer.data.split_first_chunk()? else {
            return None;
        };
        let piece = rest.strip_prefix(data.as_slice())?;
        (answer.kind == kind + 2).then(|| (*outcome, piece.to_vec()))
    }

    #[test]
    fn a_region_is_read_in_pieces_or_not_at_all() -> TestResult {
        let file: Vec<u8> = (0..=u8::MAX).cycle().take(500).collect();
        let mut slot = slot_with(&[(&format!("{DATA}/A.d750"), &file)])?;
        let bytes = file.get(128..256).ok_or("the file")?.to_vec();
        let header = region(&mut slot, 0, [0, 256, 128, 128]);
        assert_eq!(header, Some((0, bytes)), "the second piece of the header");
        let mut bytes = file.get(428..500).ok_or("the file")?.to_vec();
        bytes.resize(128, 0);
        let last = region(&mut slot, 0, [300, 200, 128, 72]);
        assert_eq!(last, Some((0, bytes)), "the end of the file, then zeros");

        let nothing = Some((1, vec![0; 128]));
        let longer = region(&mut slot, 0, [300, 201, 0, 128]);
        assert_eq!(longer, nothing, "the file ends one byte earlier");
        let other = region(&mut slot, 1, [0, 256, 0, 128]);
        assert_eq!(other, nothing, "no such file");
        let (_card, _reports) = slot.take();
        let gone = region(&mut slot, 0, [0, 256, 0, 128]);
        assert_eq!(gone, nothing, "no card");
        let short = slot.answer(&request(from_unit::READ_HEADER, &[0; 23]));
        assert_eq!(short, [], "no whole request");
        Ok(())
    }

    /// A message that writes a piece of a region: whether it begins a file, the
    /// name, the index, the length of the region, and where the piece begins.
    fn piece(
        first: bool,
        name: &str,
        index: u16,
        [length, start]: [u32; 2],
        bytes: &[u8],
    ) -> Vec<u8> {
        let mut padded = name.as_bytes().to_vec();
        padded.resize(102, 0);
        let numbers = [0xC234_5678, length, start].map(u32::to_le_bytes);
        [
            &[0, 0, u8::from(first), u8::from(!name.is_empty())][..],
            &padded,
            &index.to_le_bytes(),
            numbers.as_flattened(),
            &long(bytes.len()),
            bytes,
        ]
        .concat()
    }

    /// Write a piece, and give the outcome, the end that the answer names, and
    /// what the panel has reported before it.
    fn write(slot: &mut CardSlot, kind: u32, data: &[u8]) -> Option<(u8, u32, Vec<Message>)> {
        let mut reports = slot.answer(&request(kind, data));
        let answer = reports.pop()?;
        let ([outcome, 0, 0, 0], rest) = answer.data.split_first_chunk()? else {
            return None;
        };
        let (echo, end) = rest.split_last_chunk()?;
        let is_whole = answer.kind == kind + 2 && data.starts_with(echo) && echo.len() == 116;
        is_whole.then_some((*outcome, u32::from_le_bytes(*end), reports))
    }

    #[test]
    fn a_file_is_written_region_by_region() -> TestResult {
        const NEW: u16 = 0xFFFF;
        let kind = from_unit::WRITE_SETTINGS;
        let mut slot = slot_with(&[(&format!("{DATA}/A.d750"), b"old")])?;
        // A message with settings always has 128 bytes behind the numbers.
        let mut first = piece(true, "B", NEW, [130, 0], &[1; 128]);
        assert_eq!(write(&mut slot, kind, &first), Some((0, 128, vec![])));
        assert_eq!(
            read(&slot, &format!("{DATA}/B.d750")),
            None,
            "half a region"
        );
        first = piece(true, "B", NEW, [130, 128], &[2; 2]);
        first.extend([0xEE; 126]);
        let (outcome, end, reports) = write(&mut slot, kind, &first).ok_or("an answer")?;
        assert_eq!((outcome, end), (0, 130), "the whole region");
        let mut report = [&[2, 0, 1, 0][..], b"B.d750"].concat();
        report.resize(108, 0);
        report.extend(130_u32.to_le_bytes());
        assert_eq!(contents(&reports), [(0x0101_4402, &report[..])]);

        let behind = piece(false, "", 0, [3, 0], b"end");
        assert_eq!(write(&mut slot, kind, &behind), Some((0, 3, vec![])));
        let whole = [&[1; 128][..], &[2; 2], b"end"].concat();
        let written = read(&slot, &format!("{DATA}/B.d750"));
        assert_eq!(
            written,
            Some(whole.as_slice()),
            "one region after the other"
        );

        // A name that is taken gets a number. An index stands for the file itself.
        for number in ["B(1)", "B(2)"] {
            let taken = piece(true, "B", NEW, [1, 0], b"x");
            let (outcome, _end, reports) = write(&mut slot, kind, &taken).ok_or("an answer")?;
            assert_eq!((outcome, reports.len()), (0, 1), "another file");
            let written = read(&slot, &format!("{DATA}/{number}.d750"));
            assert_eq!(written, Some(&b"x"[..]), "{number}");
        }
        let anew = piece(true, "A.d750", 0, [3, 0], b"new");
        assert_eq!(write(&mut slot, kind, &anew), Some((0, 3, vec![])));
        let _end = write(&mut slot, kind, &behind).ok_or("an answer")?;
        let written = read(&slot, &format!("{DATA}/A.d750"));
        assert_eq!(written, Some(&b"newend"[..]), "in place of the old one");
        Ok(())
    }

    #[test]
    fn a_region_that_cannot_be_written_is_refused() -> TestResult {
        let kind = from_unit::WRITE_CALLSIGNS;
        let path = |name: &str| format!("{CALLSIGNS}/{name}.tsv");
        let mut slot = slot_with(&[])?;
        for (data, what) in [
            (piece(false, "", 0, [1, 0], b"x"), "there is no file"),
            (piece(true, "", 0, [1, 0], b"x"), "no file has this index"),
            (piece(true, "A", 0xFFFF, [9, 5], b"x"), "nothing was before"),
            (piece(true, "A/B:", 0xFFFF, [1, 0], b"x"), "no name"),
        ] {
            let outcome = write(&mut slot, kind, &data).map(|(outcome, ..)| outcome);
            assert_eq!(outcome, Some(1), "{what}");
        }
        assert_eq!(slot.card(), Some(&MemoryCard::new()), "nothing is written");
        assert_eq!(slot.answer(&request(kind, &[0; 123])), [], "too short");

        let new = piece(true, "A", 0xFFFF, [1, 0], b"x");
        for _file in 0..255 {
            let outcome = write(&mut slot, kind, &new).map(|(outcome, ..)| outcome);
            assert_eq!(outcome, Some(0), "there is room");
        }
        assert!(read(&slot, &path("A(254)")).is_some(), "the last one");
        let outcome = write(&mut slot, kind, &new).map(|(outcome, ..)| outcome);
        assert_eq!(outcome, Some(5), "too many files");
        let (_card, _reports) = slot.take();
        let outcome = write(&mut slot, kind, &new).map(|(outcome, ..)| outcome);
        assert_eq!(outcome, Some(1), "no card");
        Ok(())
    }

    /// Read a line of the first list of callsigns, up to its zero: from the top
    /// or where the last line ended, in UTF-16 or in single bytes.
    fn line(slot: &mut CardSlot, from_the_top: bool, is_wide: bool) -> Option<(u8, Vec<u8>)> {
        let mut line = Vec::new();
        let mut outcomes = Vec::new();
        for start in [0, 128, 256, 384_u32] {
            let numbers = [0xC234_5678, 512, start, 128].map(u32::to_le_bytes);
            let flags = [0, 0, u8::from(is_wide), u8::from(from_the_top)];
            let data = [&[7, 0, 0, 0][..], &flags, numbers.as_flattened()].concat();
            let answers = slot.answer(&request(from_unit::READ_CALLSIGNS, &data));
            let [answer] = answers.as_slice() else {
                return None;
            };
            let ([outcome, 0, 7, 0], rest) = answer.data.split_first_chunk()? else {
                return None;
            };
            outcomes.push(*outcome);
            line.extend(rest.strip_prefix(data.get(4..)?)?);
        }
        let end = if is_wide {
            2 * line
                .as_chunks::<2>()
                .0
                .iter()
                .position(|unit| *unit == [0; 2])?
        } else {
            line.iter().position(|byte| *byte == 0)?
        };
        line.truncate(end);
        (line.len() < 512 && outcomes.get(1..)?.iter().all(|outcome| *outcome == 0))
            .then(|| outcomes.first().map(|outcome| (*outcome, line)))?
    }

    #[test]
    fn a_list_is_read_line_by_line() -> TestResult {
        let wide = |text: &str| -> Vec<u8> {
            let units = text.encode_utf16().map(u16::to_le_bytes);
            units.flatten().collect()
        };
        let long = "x".repeat(200);
        let list = wide(&format!("\u{feff}Name\r\n{long}\r\nā\r\n"));
        let path = format!("{CALLSIGNS}/A.tsv");
        let mut slot = slot_with(&[(&path, &list)])?;
        for _pass in 0..2 {
            let first = line(&mut slot, true, true);
            assert_eq!(first, Some((0, wide("\u{feff}Name\r\n"))), "from the top");
            for text in [format!("{long}\r\n"), "ā\r\n".to_owned()] {
                assert_eq!(line(&mut slot, false, true), Some((0, wide(&text))));
            }
            let end = line(&mut slot, false, true).map(|(outcome, _line)| outcome);
            assert_eq!(end, Some(7), "the end of the file");
        }

        let mut slot = slot_with(&[(&path, b"Name\r\nW1AW\r\n")])?;
        let as_wide = line(&mut slot, true, true).map(|(outcome, _line)| outcome);
        assert_eq!(as_wide, Some(2), "it is not in UTF-16");
        assert_eq!(
            line(&mut slot, true, false),
            Some((0, b"Name\r\n".to_vec()))
        );
        assert_eq!(
            line(&mut slot, false, false),
            Some((0, b"W1AW\r\n".to_vec()))
        );
        let (_card, _reports) = slot.take();
        let outcome = |piece: &Message| piece.data.first().copied();
        let gone = slot.answer(&request(from_unit::READ_CALLSIGNS, &[0; 24]));
        assert_eq!(gone.first().and_then(outcome), Some(1), "no card");
        Ok(())
    }

    #[test]
    fn a_last_line_without_an_end_gets_an_older_one() -> TestResult {
        let path = format!("{CALLSIGNS}/A.tsv");
        let mut slot = slot_with(&[(&path, b"a long line\r\nshort")])?;
        let first = line(&mut slot, true, false);
        assert_eq!(first, Some((0, b"a long line\r\n".to_vec())));
        // Behind the last line comes what the panel had in this place before.
        assert_eq!(
            line(&mut slot, false, false),
            Some((0, b"shortg line\r\n".to_vec()))
        );

        let mut slot = slot_with(&[(&path, b"no end")])?;
        let only = line(&mut slot, true, false);
        assert_eq!(only, Some((2, b"no end".to_vec())), "there is no older one");
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn the_card_stays_in_the_slot_when_the_unit_starts_again() -> TestResult {
        let image = release([0x1000, 0x100, 0x100], &ANSWERING).deck_image();
        let radio = EmulatedRadio::power_on(&image)?;
        assert_eq!(radio.card()?, None, "a new radio has no card");
        let mut card = MemoryCard::new();
        card.write("A.txt", b"text")?;
        radio.insert_card(card.clone())?;
        let mut connection = radio.connect(Port::PanelUsb).await?;
        connection.write(b"?E").await?;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(radio.starts()?, 2, "it has started again");
        assert_eq!(radio.card()?.as_ref(), Some(&card), "it is still there");
        assert_eq!(radio.take_card()?, Some(card), "and comes out");
        assert_eq!(radio.take_card()?, None, "once");
        Ok(())
    }
}
