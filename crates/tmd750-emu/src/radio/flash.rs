//! The flash memory that holds the program and everything that the main unit
//! remembers: a parallel NOR chip with 16 data lines and the AMD command set.

/// Size of the chip in bytes.
pub(super) const FLASH_BYTES: usize = 0x0200_0000;
/// Bytes that are erased together.
const SECTOR_BYTES: usize = 0x2_0000;
/// What an erased byte reads.
pub(super) const ERASED: u8 = 0xFF;
/// Address lines that count while a command is entered.
const COMMAND_ADDRESS: usize = 0xFFF;
/// Where the first and the third word of a command go.
const FIRST_UNLOCK: usize = 0xAAA;
/// Where the second word of a command goes.
const SECOND_UNLOCK: usize = 0x554;
/// What each half word of the chip reads while it erases a sector: a bit that
/// says so, and two that change at every reading.
const ERASING: u32 = 0x0008_0008;
const TOGGLING: u32 = 0x0044_0044;

/// How far the entry of a command has come.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Command {
    /// The chip can be read.
    Idle,
    /// The first unlock word was written.
    HalfUnlocked,
    /// Both unlock words were written.
    Unlocked,
    /// The next word is programmed.
    Program,
    /// An erase command was entered and needs its own unlock words.
    Erase,
    /// The first unlock word of the erase command was written.
    EraseHalfUnlocked,
    /// The next command erases a sector.
    EraseUnlocked,
    /// The next word tells how many words the write buffer gets.
    BufferCount,
    /// The write buffer is being filled.
    BufferFill {
        /// Words that are still to come.
        missing: usize,
        /// Address and value of each word.
        words: Vec<(usize, u16)>,
    },
}

/// The chip with its contents.
#[derive(Debug)]
pub(super) struct Flash {
    contents: Vec<u8>,
    command: Command,
    /// How long it takes to erase a sector, in timer counts.
    erase_counts: u64,
    /// Until when the chip erases. It neither reads nor takes commands then.
    busy_until: u64,
    /// The bits that changed at the last reading of the busy chip.
    toggled: u32,
    erased_sectors: u32,
}

impl Flash {
    /// A chip with these contents, erased where they end. It erases a sector at
    /// once.
    pub(super) fn new(mut contents: Vec<u8>) -> Self {
        contents.resize(FLASH_BYTES, ERASED);
        Self {
            contents,
            command: Command::Idle,
            erase_counts: 0,
            busy_until: 0,
            toggled: 0,
            erased_sectors: 0,
        }
    }

    /// Take the contents from a chip that is no longer used.
    pub(super) fn take_contents(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.contents)
    }

    /// Let the chip take this long to erase a sector.
    pub(super) const fn set_erase_counts(&mut self, counts: u64) {
        self.erase_counts = counts;
    }

    /// How many sectors were erased.
    pub(super) const fn erased_sectors(&self) -> u32 {
        self.erased_sectors
    }

    /// Read `size` bytes at the time `now`, the lowest address in the lowest
    /// bits.
    pub(super) fn read(&mut self, now: u64, address: usize, size: usize) -> u32 {
        if now < self.busy_until {
            self.toggled ^= TOGGLING;
            return ERASING | self.toggled;
        }
        (address..address.saturating_add(size))
            .rev()
            .fold(0, |value, at| {
                value << 8 | u32::from(self.contents.get(at).copied().unwrap_or(ERASED))
            })
    }

    /// A word that the unit writes at the time `now`: a part of a command, or
    /// data for it.
    pub(super) fn write(&mut self, now: u64, address: usize, value: u16) {
        if now < self.busy_until {
            return;
        }
        let line = address & COMMAND_ADDRESS;
        let command = std::mem::replace(&mut self.command, Command::Idle);
        self.command = match (command, value) {
            (Command::Program, _) => {
                self.program(address, value);
                Command::Idle
            }
            (Command::BufferCount, _) => Command::BufferFill {
                missing: usize::from(value) + 1,
                words: Vec::new(),
            },
            (Command::BufferFill { missing, mut words }, _) if missing > 0 => {
                words.push((address, value));
                Command::BufferFill {
                    missing: missing - 1,
                    words,
                }
            }
            (Command::BufferFill { words, .. }, 0x29) => {
                for (address, value) in words {
                    self.program(address, value);
                }
                Command::Idle
            }
            (Command::Idle, 0xAA) if line == FIRST_UNLOCK => Command::HalfUnlocked,
            (Command::HalfUnlocked, 0x55) if line == SECOND_UNLOCK => Command::Unlocked,
            (Command::Unlocked, 0xA0) => Command::Program,
            (Command::Unlocked, 0x25) => Command::BufferCount,
            (Command::Unlocked, 0x80) => Command::Erase,
            (Command::Erase, 0xAA) if line == FIRST_UNLOCK => Command::EraseHalfUnlocked,
            (Command::EraseHalfUnlocked, 0x55) if line == SECOND_UNLOCK => Command::EraseUnlocked,
            (Command::EraseUnlocked, 0x30) => {
                self.erase(address);
                self.busy_until = now.saturating_add(self.erase_counts);
                Command::Idle
            }
            _ => Command::Idle,
        };
    }

    /// Programming can only clear bits.
    fn program(&mut self, address: usize, value: u16) {
        let word = address & !1;
        for (at, byte) in (word..).zip(value.to_le_bytes()) {
            if let Some(stored) = self.contents.get_mut(at) {
                *stored &= byte;
            }
        }
    }

    fn erase(&mut self, address: usize) {
        let first = address / SECTOR_BYTES * SECTOR_BYTES;
        if let Some(sector) = self.contents.get_mut(first..first + SECTOR_BYTES) {
            sector.fill(ERASED);
            self.erased_sectors += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNLOCK: [(usize, u16); 2] = [(FIRST_UNLOCK, 0xAA), (SECOND_UNLOCK, 0x55)];

    fn enter(flash: &mut Flash, words: &[(usize, u16)]) {
        for (address, value) in UNLOCK.iter().chain(words) {
            flash.write(0, *address, *value);
        }
    }

    fn erase(flash: &mut Flash, address: usize) {
        enter(flash, &[(FIRST_UNLOCK, 0x80)]);
        enter(flash, &[(address, 0x30)]);
    }

    #[test]
    fn programming_clears_bits_and_erasing_sets_a_sector() {
        let mut flash = Flash::new(vec![0; 2]);
        assert_eq!(flash.read(0, 0, 4), 0xFFFF_0000, "erased where nothing was");
        enter(&mut flash, &[(FIRST_UNLOCK, 0xA0), (0x2_0010, 0x1234)]);
        assert_eq!(flash.read(0, 0x2_0010, 2), 0x1234, "programmed");
        enter(&mut flash, &[(FIRST_UNLOCK, 0xA0), (0x2_0010, 0xFF0F)]);
        assert_eq!(flash.read(0, 0x2_0010, 2), 0x1204, "bits only go to zero");
        assert_eq!(flash.erased_sectors(), 0, "none yet");
        erase(&mut flash, 0x3_FFFE);
        assert_eq!(flash.read(0, 0x2_0010, 2), 0xFFFF, "its sector is erased");
        assert_eq!(flash.read(0, 0, 2), 0, "the one before it is not");
        assert_eq!(flash.erased_sectors(), 1, "one");
        assert_eq!(flash.take_contents().len(), FLASH_BYTES, "size");
    }

    #[test]
    fn a_chip_that_erases_says_so_and_takes_no_command() {
        const TIME: u64 = 100;
        const CHANGING: u32 = 0x44;
        let mut flash = Flash::new(vec![0; 2]);
        flash.set_erase_counts(TIME);
        erase(&mut flash, 0);
        let [first, second] = [(); 2].map(|()| flash.read(TIME - 1, 0x4_0000, 2));
        assert_eq!(first ^ second, TOGGLING, "bits that change");
        assert_eq!(first & second & 0xFF, 0x08, "a bit that does not");
        assert_ne!(first & CHANGING, second & CHANGING, "in the low byte too");
        enter(&mut flash, &[(FIRST_UNLOCK, 0xA0), (0x10, 0)]);
        assert_eq!(flash.read(TIME, 0x10, 2), 0xFFFF, "the command was ignored");
        assert_eq!(flash.read(TIME, 0, 2), 0xFFFF, "erased");
    }

    #[test]
    fn a_write_buffer_is_programmed_when_it_is_confirmed() {
        let mut flash = Flash::new(Vec::new());
        let fill = [(0x100, 0x25), (0x100, 1), (0x100, 0x1111), (0x102, 0x2222)];
        enter(&mut flash, &fill);
        assert_eq!(flash.read(0, 0x100, 4), u32::MAX, "only in the buffer");
        flash.write(0, 0x100, 0x29);
        assert_eq!(flash.read(0, 0x100, 4), 0x2222_1111, "both words");
        let fill = [(0x200, 0x25), (0x200, 1), (0x200, 0x1111), (0x202, 0x2222)];
        enter(&mut flash, &fill);
        flash.write(0, 0x200, 0xF0);
        flash.write(0, 0x200, 0x29);
        assert_eq!(flash.read(0, 0x200, 4), u32::MAX, "given up");
    }

    #[test]
    fn an_unfinished_command_changes_nothing() {
        let mut flash = Flash::new(Vec::new());
        flash.write(0, FIRST_UNLOCK, 0xAA);
        flash.write(0, FIRST_UNLOCK, 0x55);
        flash.write(0, FIRST_UNLOCK, 0xA0);
        flash.write(0, 0x10, 0);
        assert_eq!(flash.read(0, 0x10, 2), 0xFFFF, "wrong second address");
        enter(&mut flash, &[(FIRST_UNLOCK, 0xF0), (0x10, 0)]);
        assert_eq!(flash.read(0, 0x10, 2), 0xFFFF, "a reset ends the command");
        enter(&mut flash, &[(FIRST_UNLOCK, 0x80), (0x10, 0x30)]);
        assert_eq!(flash.read(0, 0x10, 2), 0xFFFF, "erasing needs two unlocks");
    }

    #[test]
    fn nothing_is_beyond_the_end() {
        let mut flash = Flash::new(vec![0; FLASH_BYTES]);
        assert_eq!(flash.read(0, FLASH_BYTES - 1, 2), 0xFF00, "the last byte");
        assert_eq!(flash.read(0, usize::MAX, 4), 0, "no address follows");
        erase(&mut flash, FLASH_BYTES);
        enter(&mut flash, &[(FIRST_UNLOCK, 0xA0), (FLASH_BYTES, 0)]);
        assert_eq!(flash.read(0, FLASH_BYTES - 1, 1), 0, "unchanged");
    }
}
