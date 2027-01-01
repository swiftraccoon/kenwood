//! A TM-D750 whose main unit runs its own firmware.
//!
//! [`EmulatedRadio`] powers up a decrypted deck image. The program of the main
//! unit runs unchanged, on an emulated processor with the timers, interrupts,
//! serial ports and flash memory that it uses. A [`Connection`] to one of its
//! ports is a [`Transport`](kenwood_transport::Transport), so everything in
//! `kenwood-tmd750` that talks to a radio can talk to this one, and the answer
//! is the firmware's own.
//!
//! The other parts of the radio are stand-ins, which do what the program waits
//! for and nothing more:
//!
//! - The operation panel keeps the clock and the start-up pictures, has a
//!   tuning dial, a volume and a squelch knob for each band, and its keys, and
//!   carries the bytes of its USB port and of Bluetooth. Those take as long as
//!   the serial line inside the radio needs for them, at the speed that the
//!   main unit sets. It answers the main unit after one millisecond. In place
//!   of a display,
//!   [`take_display_texts`](EmulatedRadio::take_display_texts) gives out the
//!   texts that the main unit has for it.
//! - Its slot takes a [`MemoryCard`] with files that the menus of the main unit
//!   import, and it stores those that they export.
//! - Its GPS receiver reports the sentences that
//!   [`receive_gps_sentence`](EmulatedRadio::receive_gps_sentence) gives it.
//! - The radio-frequency board names itself and reports every transmit
//!   frequency as locked. [`is_transmitting`](EmulatedRadio::is_transmitting)
//!   says whether the main unit has turned a transmitter on, and
//!   [`take_transmissions`](EmulatedRadio::take_transmissions) on which band
//!   and frequency it did.
//! - The signal processor receives the packets that
//!   [`receive_packet`](EmulatedRadio::receive_packet) gives it, and sends
//!   those of the main unit, which
//!   [`take_sent_packets`](EmulatedRadio::take_sent_packets) gives out. It
//!   finds the channel free at all times. While the radio transmits in DV or
//!   DR, it hands over silence as the voice, and
//!   [`take_sent_calls`](EmulatedRadio::take_sent_calls) gives out the calls. A
//!   call can have data in place of voice, also one that
//!   [`receive_data_call`](EmulatedRadio::receive_data_call) lets a band
//!   receive: nine bytes of data take 20 ms, as the voice does. How long they
//!   take in a real radio is not known. A D-STAR call that a computer sends in
//!   Terminal Mode is played without a sound, and the main unit gets its
//!   header, its text and its GPS data. Every other command is taken, and
//!   nothing is done with it.
//!
//! There is no signal other than these packets and calls, no sound and no
//! picture, and the main unit has neither its USB port nor its own slot for a
//! memory card.
//! An answer from this radio shows what the main unit's program does. It does
//! not show what a real radio does with its other parts, and no real radio
//! takes part.
//!
//! # Time
//!
//! The radio's time follows the clock of Tokio. It is worked out when the
//! radio or a connection is used, and the calling thread waits for it. In a
//! test with a paused clock, a session takes only the time of the computation
//! and goes the same way every time.
//!
//! # Faults
//!
//! This radio loses no byte and stores everything at once, unless it is told
//! otherwise. [`add_fault`](EmulatedRadio::add_fault) loses, damages or delays
//! a message between a computer and the main unit, and
//! [`set_erase_time`](EmulatedRadio::set_erase_time) makes the flash memory
//! take its time. Both show what a program does then.
//!
//! # Example
//!
//! ```no_run
//! use kenwood_tmd750::Radio;
//! use tmd750_emu::radio::{EmulatedRadio, Port};
//!
//! # async fn identify() -> Result<(), Box<dyn std::error::Error>> {
//! let image = std::fs::read("deck.bin")?;
//! let emulated = EmulatedRadio::power_on(&image)?;
//! let mut radio = Radio::new(emulated.connect(Port::PanelUsb).await?);
//! println!("{:?}", radio.identify().await?);
//! # Ok(())
//! # }
//! ```

use std::fmt;
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

use kenwood_tmd750::types::{Band, SquelchLevel, StepCount, StepDirection, VolumeLevel};
use tokio::time::Instant;

pub use card::MemoryCard;
pub use connection::Connection;
pub use faults::{Direction, Fault};
pub use host::EmulatedHost;
pub use panel::Key;
pub use signal_processor::{DataCall, SentCall};
pub use stand_ins::Transmission;
pub use storage::Storage;

use crate::error::{EmuError, Result};
use panel::Knob;
use storage::Program;
use unit::Unit;

mod calendar;
mod card;
mod clock;
mod connection;
mod devices;
mod dma;
mod faults;
mod flash;
mod host;
mod interrupts;
mod machine;
mod panel;
mod pins;
mod serial;
mod signal_processor;
mod stand_ins;
mod storage;
#[cfg(test)]
mod test_image;
#[cfg(test)]
mod tests;
mod time;
mod timer;
mod unit;

/// Time between two looks whether the radio has started.
const START_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// A port through which a computer reaches an [`EmulatedRadio`]. Both belong
/// to the operation panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Port {
    /// The USB port of the operation panel.
    PanelUsb,
    /// The serial port over Bluetooth.
    Bluetooth,
}

impl fmt::Display for Port {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::PanelUsb => "the USB port of the operation panel",
            Self::Bluetooth => "the Bluetooth serial port",
        })
    }
}

/// Work for the thread that owns the unit.
type Task = Box<dyn FnOnce(&mut Unit) + Send>;

/// The thread with the unit. The emulated processor cannot move between
/// threads, so the work goes to it.
#[derive(Debug)]
struct Shared {
    tasks: Option<mpsc::Sender<Task>>,
    thread: Option<JoinHandle<()>>,
    switched_on: Instant,
}

impl Drop for Shared {
    fn drop(&mut self) {
        // The thread ends when nobody can send it work any more.
        drop(self.tasks.take());
        if let Some(thread) = self.thread.take() {
            let _ended = thread.join();
        }
    }
}

/// A TM-D750 whose main unit runs its own firmware. The [module](self) says
/// what is emulated and what is not.
///
/// Clones are handles to the same radio, and every [`Connection`] holds one.
/// The radio is gone when the last of them is dropped. Use
/// [`power_off`](Self::power_off) to keep what it has stored.
///
/// When the firmware cannot go on, every call returns
/// [`EmuError::RadioStopped`].
#[derive(Debug, Clone)]
pub struct EmulatedRadio {
    shared: Arc<Shared>,
}

impl EmulatedRadio {
    /// Switch on a factory-new radio with this firmware: a whole decrypted
    /// deck image with its header.
    ///
    /// # Errors
    /// Returns [`EmuError::Image`] when `image` is no such image,
    /// [`EmuError::InvalidDeck`] when a section of it is too long for the flash,
    /// [`EmuError::Unicorn`] when the processor cannot be set up, and
    /// [`EmuError::Stream`] when no thread can be started.
    pub fn power_on(image: &[u8]) -> Result<Self> {
        Self::power_on_with(image, Storage::new())
    }

    /// Switch on a radio with this firmware and with what a radio has stored
    /// before.
    ///
    /// # Errors
    /// Returns the same errors as [`power_on`](Self::power_on).
    pub fn power_on_with(image: &[u8], storage: Storage) -> Result<Self> {
        let program = Program::from_image(image)?;
        let (tasks, work) = mpsc::channel::<Task>();
        let (tell, told) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("emulated TM-D750".to_owned())
            .spawn(move || match Unit::power_on(program, storage) {
                Ok(mut unit) => {
                    let _told = tell.send(Ok(()));
                    for task in work {
                        task(&mut unit);
                    }
                }
                Err(error) => {
                    let _told = tell.send(Err(error));
                }
            })?;
        told.recv().unwrap_or_else(|_closed| Err(thread_ended()))?;
        Ok(Self {
            shared: Arc::new(Shared {
                tasks: Some(tasks),
                thread: Some(thread),
                switched_on: Instant::now(),
            }),
        })
    }

    /// Time since the radio was switched on.
    #[must_use]
    pub fn uptime(&self) -> Duration {
        self.shared.switched_on.elapsed()
    }

    fn now(&self) -> u64 {
        time::counts(self.uptime())
    }

    /// Give the unit's thread something to do.
    fn hand_over(&self, task: impl FnOnce(&mut Unit) + Send + 'static) {
        if let Some(tasks) = &self.shared.tasks {
            // Without its thread the radio has stopped, which the next answer
            // tells.
            let _sent = tasks.send(Box::new(task));
        }
    }

    /// Let the unit's thread work something out, and wait for the answer.
    fn with<A: Send + 'static>(
        &self,
        task: impl FnOnce(&mut Unit) -> Result<A> + Send + 'static,
    ) -> Result<A> {
        let (tell, told) = mpsc::sync_channel(1);
        self.hand_over(move |unit| {
            let _told = tell.send(task(unit));
        });
        told.recv().unwrap_or_else(|_closed| Err(thread_ended()))
    }

    /// Whether the main unit has finished its start.
    fn is_ready(&self) -> Result<bool> {
        let now = self.now();
        self.with(move |unit| {
            unit.run(now, None)?;
            Ok(unit.is_ready())
        })
    }

    /// How often the main unit has started. It starts again by itself after a
    /// reset, at the end of a programming session, and once when a new radio
    /// has filled its memory with defaults.
    ///
    /// # Errors
    /// Returns [`EmuError::RadioStopped`] when the radio does not run.
    pub fn starts(&self) -> Result<u32> {
        let now = self.now();
        self.with(move |unit| {
            unit.run(now, None)?;
            Ok(unit.panel().starts())
        })
    }

    /// Open a port. Ports appear after at least four simulated seconds and
    /// once the panel has sent any pending startup reports.
    ///
    /// # Errors
    /// Returns [`EmuError::PortInUse`] when another connection has the port,
    /// and [`EmuError::RadioStopped`] when the radio does not run.
    pub fn open(&self, port: Port) -> Result<Option<Connection>> {
        if !self.is_ready()? {
            return Ok(None);
        }
        let start =
            self.with(move |unit| unit.panel().open(port).ok_or(EmuError::PortInUse { port }))?;
        Ok(Some(Connection::new(self.clone(), port, start)))
    }

    /// Wait until the radio has started, and open a port.
    ///
    /// # Errors
    /// Returns the same errors as [`open`](Self::open).
    pub async fn connect(&self, port: Port) -> Result<Connection> {
        loop {
            if let Some(connection) = self.open(port)? {
                return Ok(connection);
            }
            tokio::time::sleep(START_POLL_INTERVAL).await;
        }
    }

    /// Turn the volume knob of a band. The radio takes the positions of its
    /// knobs when they are turned, and all of them again at every start. It also
    /// goes back to the positions of the volume knobs when the display changes
    /// between one band and both.
    ///
    /// A real radio goes back to them more often, such as when a band begins to be
    /// heard. That needs the signal processor, which does not run here.
    ///
    /// # Errors
    /// Returns [`EmuError::RadioStopped`] when the radio does not run.
    pub fn turn_volume_knob(&self, band: Band, level: VolumeLevel) -> Result<()> {
        self.turn(Knob::Volume, band, level.as_raw())
    }

    /// Turn the squelch knob of a band, as
    /// [`turn_volume_knob`](Self::turn_volume_knob) does with the volume.
    ///
    /// # Errors
    /// Returns [`EmuError::RadioStopped`] when the radio does not run.
    pub fn turn_squelch_knob(&self, band: Band, level: SquelchLevel) -> Result<()> {
        self.turn(Knob::Squelch, band, level.as_raw())
    }

    fn turn(&self, knob: Knob, band: Band, level: u8) -> Result<()> {
        let now = self.now();
        self.with(move |unit| {
            unit.run(now, None)?;
            unit.turn(knob, band.into(), level);
            Ok(())
        })
    }

    /// Turn the tuning dial by some clicks, all at once.
    ///
    /// The control band goes one tuning step further with each click, or one
    /// channel or repeater.
    ///
    /// # Errors
    /// Returns [`EmuError::RadioStopped`] when the radio does not run.
    pub fn turn_dial(&self, direction: StepDirection, clicks: StepCount) -> Result<()> {
        let now = self.now();
        self.with(move |unit| {
            unit.run(now, None)?;
            unit.turn_dial(direction, clicks);
            Ok(())
        })
    }

    /// Press a key, and let it go after `time`.
    ///
    /// `[CALL]`, `[VFO]` and `[MR]` select how the control band is tuned when
    /// they are pressed for a moment. When one is held for more than a second, it
    /// starts a scan there. In the menu, 50 ms are enough for a key, and 300 ms
    /// before the next one.
    ///
    /// A key stays down when the call is dropped before its end.
    ///
    /// # Errors
    /// Returns [`EmuError::RadioStopped`] when the radio does not run.
    pub async fn hold_key(&self, key: Key, time: Duration) -> Result<()> {
        self.press(key, true)?;
        tokio::time::sleep(time).await;
        self.press(key, false)
    }

    fn press(&self, key: Key, is_down: bool) -> Result<()> {
        let now = self.now();
        self.with(move |unit| {
            unit.run(now, None)?;
            unit.press(key, is_down);
            Ok(())
        })
    }

    /// Take the texts that the main unit has given to the display since the
    /// last call, in their order: the title of a menu or a list, its rows, each
    /// line of a question or a note, and what is being entered. The last 1,000
    /// are kept. What the display gets as a number or as a symbol is not among
    /// them.
    ///
    /// # Errors
    /// Returns [`EmuError::RadioStopped`] when the radio does not run.
    pub fn take_display_texts(&self) -> Result<Vec<String>> {
        let now = self.now();
        self.with(move |unit| {
            unit.run(now, None)?;
            Ok(unit.panel().take_texts())
        })
    }

    /// Put a memory card into the slot of the operation panel, in place of one that
    /// is there. It stays in the slot when the main unit starts again.
    ///
    /// The main unit uses this slot while its setting `SD Card Slot` (Menu 850) is
    /// `Operation Panel`. In a new radio it is `Main Unit`, and that slot is
    /// empty here.
    ///
    /// This imports the settings, channels and lists of a file with Menu 810:
    ///
    /// ```no_run
    /// use std::time::Duration;
    /// use tmd750_emu::radio::{EmulatedRadio, Key, MemoryCard};
    ///
    /// # async fn import(
    /// #     emulated: EmulatedRadio,
    /// #     file: Vec<u8>,
    /// # ) -> Result<(), Box<dyn std::error::Error>> {
    /// let mut card = MemoryCard::new();
    /// card.write("KENWOOD/TM-D750/SETTINGS/DATA/BACKUP.d750", file)?;
    /// emulated.insert_card(card)?;
    ///
    /// let press = async |key| {
    ///     emulated.hold_key(key, Duration::from_millis(50)).await?;
    ///     tokio::time::sleep(Duration::from_millis(300)).await;
    ///     Ok::<(), tmd750_emu::EmuError>(())
    /// };
    /// // The number of the menu, then the marked file.
    /// for key in [Key::Menu, Key::Digit8, Key::Digit1, Key::Digit0, Key::Dial] {
    ///     press(key).await?;
    /// }
    /// // The radio reads the file, waits for `[OK]`, and starts again. It never
    /// // does that with a file that it refuses.
    /// let starts = emulated.starts()?;
    /// tokio::time::timeout(Duration::from_secs(60), async {
    ///     while emulated.starts()? == starts {
    ///         press(Key::Ok).await?;
    ///     }
    ///     Ok::<(), tmd750_emu::EmuError>(())
    /// })
    /// .await??;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    /// Returns [`EmuError::RadioStopped`] when the radio does not run.
    pub fn insert_card(&self, card: MemoryCard) -> Result<()> {
        let now = self.now();
        self.with(move |unit| {
            unit.run(now, None)?;
            unit.insert_card(card);
            Ok(())
        })
    }

    /// A copy of the memory card in the slot, with all that the main unit has
    /// written so far.
    ///
    /// # Errors
    /// Returns [`EmuError::RadioStopped`] when the radio does not run.
    pub fn card(&self) -> Result<Option<MemoryCard>> {
        let now = self.now();
        self.with(move |unit| {
            unit.run(now, None)?;
            Ok(unit.panel().card_slot().card().cloned())
        })
    }

    /// Take the memory card out of the slot.
    ///
    /// # Errors
    /// Returns [`EmuError::RadioStopped`] when the radio does not run.
    pub fn take_card(&self) -> Result<Option<MemoryCard>> {
        let now = self.now();
        self.with(move |unit| {
            unit.run(now, None)?;
            Ok(unit.take_card())
        })
    }

    /// Whether the main unit has a transmitter of the radio-frequency board turned
    /// on. It has none on during a call in Terminal Mode, which goes to the modem
    /// alone.
    ///
    /// # Errors
    /// Returns [`EmuError::RadioStopped`] when the radio does not run.
    pub fn is_transmitting(&self) -> Result<bool> {
        let now = self.now();
        self.with(move |unit| {
            unit.run(now, None)?;
            Ok(unit.is_transmitting())
        })
    }

    /// Take the transmissions that have begun since the last call: of voice,
    /// packets and data, in their order. A new start of the main unit clears them.
    ///
    /// None is left out: when the main unit turns a transmitter on and has not
    /// said on which band and frequency, the radio stops with an error.
    ///
    /// # Errors
    /// Returns [`EmuError::RadioStopped`] when the radio does not run.
    pub fn take_transmissions(&self) -> Result<Vec<Transmission>> {
        let now = self.now();
        self.with(move |unit| {
            unit.run(now, None)?;
            Ok(unit.take_transmissions())
        })
    }

    /// Let the radio receive a packet over the air: an AX.25 frame without its
    /// checksum. The main unit decides what to do with it. While it is starting,
    /// the packet is lost.
    ///
    /// # Errors
    /// Returns [`EmuError::PacketTooLong`] for more than 4,096 bytes, and
    /// [`EmuError::RadioStopped`] when the radio does not run.
    pub fn receive_packet(&self, packet: &[u8]) -> Result<()> {
        let now = self.now();
        let packet = packet.to_vec();
        self.with(move |unit| {
            unit.run(now, None)?;
            unit.receive_packet(&packet)
        })
    }

    /// Take the packets that the radio has sent since the last call, as AX.25
    /// frames without their checksums. One is there as soon as it was on the air
    /// to its end, at 1,200 bits per second. A new start of the main unit clears
    /// them.
    ///
    /// # Errors
    /// Returns [`EmuError::RadioStopped`] when the radio does not run.
    pub fn take_sent_packets(&self) -> Result<Vec<Vec<u8>>> {
        let now = self.now();
        self.with(move |unit| {
            unit.run(now, None)?;
            Ok(unit.take_sent_packets())
        })
    }

    /// Let a band receive a D-STAR call with data in place of voice. The main unit
    /// passes the data on to the port of its setting `DV/DR` (Menu 985). Calls
    /// that are given at once come one after the other. While the main unit is
    /// starting, the call is lost.
    ///
    /// The signal is strong and has no noise as long as the call goes on, so the
    /// main unit opens the squelch for it. A band that transmits itself hears
    /// nothing, and when it misses a part of a call, it misses the rest, too.
    ///
    /// # Errors
    /// Returns [`EmuError::RadioStopped`] when the radio does not run.
    pub fn receive_data_call(&self, band: Band, call: DataCall) -> Result<()> {
        let now = self.now();
        self.with(move |unit| {
            unit.run(now, None)?;
            unit.receive_data_call(band, &call);
            Ok(())
        })
    }

    /// Take the D-STAR calls that the radio has sent since the last time, with
    /// voice or with data in place of it. One is there as soon as it has ended or
    /// was cut off, with the data that were on the air until then. A call to the
    /// modem of a computer is not on the air, and not among them. A new start of
    /// the main unit clears them.
    ///
    /// The header of a call takes 154 ms, and each frame 20 ms. One that is cut off
    /// before the end of its header is left out.
    ///
    /// # Errors
    /// Returns [`EmuError::RadioStopped`] when the radio does not run.
    pub fn take_sent_calls(&self) -> Result<Vec<SentCall>> {
        let now = self.now();
        self.with(move |unit| {
            unit.run(now, None)?;
            Ok(unit.take_sent_calls())
        })
    }

    /// Let the GPS receiver report a sentence, which is given here without its
    /// line end. Nothing happens while the radio has its receiver switched off.
    ///
    /// # Errors
    /// Returns [`EmuError::RadioStopped`] when the radio does not run.
    pub fn receive_gps_sentence(&self, sentence: &str) -> Result<()> {
        let now = self.now();
        let sentence = sentence.to_owned();
        self.with(move |unit| {
            unit.run(now, None)?;
            unit.receive_gps_sentence(&sentence);
            Ok(())
        })
    }

    /// Let something go wrong with a message between a computer and the main unit.
    ///
    /// A fault waits for a message that it fits. Faults of the same
    /// [`Direction`] happen one after the other: the second counts the messages
    /// after the one that the first has happened to. They wait on when the radio
    /// starts again.
    ///
    /// # Errors
    /// Returns [`EmuError::RadioStopped`] when the radio does not run.
    pub fn add_fault(&self, fault: Fault) -> Result<()> {
        let now = self.now();
        self.with(move |unit| {
            unit.run(now, None)?;
            unit.add_fault(fault);
            Ok(())
        })
    }

    /// How many faults have not happened yet.
    ///
    /// # Errors
    /// Returns [`EmuError::RadioStopped`] when the radio does not run.
    pub fn waiting_faults(&self) -> Result<usize> {
        let now = self.now();
        self.with(move |unit| {
            unit.run(now, None)?;
            Ok(unit.waiting_faults())
        })
    }

    /// Let the flash memory take this long to erase a block of 128 KiB, which
    /// takes no time at first.
    ///
    /// The main unit keeps its settings in the flash. It writes every change to a
    /// new place, and when a block is full it moves what is still in use and
    /// erases the block. The answer to a write in programming mode comes after
    /// that. The main unit answers other requests meanwhile.
    ///
    /// # Errors
    /// Returns [`EmuError::RadioStopped`] when the radio does not run.
    pub fn set_erase_time(&self, time: Duration) -> Result<()> {
        let now = self.now();
        self.with(move |unit| {
            unit.run(now, None)?;
            unit.set_erase_counts(time::counts(time));
            Ok(())
        })
    }

    /// How many blocks of the flash memory the main unit has erased since it was
    /// switched on.
    ///
    /// # Errors
    /// Returns [`EmuError::RadioStopped`] when the radio does not run.
    pub fn erased_blocks(&self) -> Result<u32> {
        let now = self.now();
        self.with(move |unit| {
            unit.run(now, None)?;
            Ok(unit.erased_sectors())
        })
    }

    /// A computer with this radio at its USB port, for
    /// `kenwood_tmd750::TmD750::find_with`. It is paired with the radio, too, for
    /// `kenwood_tmd750::TmD750::with_host`.
    #[must_use]
    pub fn host(&self) -> EmulatedHost {
        EmulatedHost::new(self.clone())
    }

    /// Switch the radio off, and take out what it keeps. As in a real radio,
    /// the main unit saves its changes when its supply goes.
    ///
    /// A memory card is not part of that: [`take_card`](Self::take_card) gives it
    /// back before. Other handles and connections report that the radio has
    /// stopped.
    ///
    /// # Errors
    /// Returns [`EmuError::RadioStopped`] when the radio does not run.
    pub fn power_off(self) -> Result<Storage> {
        let now = self.now();
        self.with(move |unit| unit.switch_off(now))
    }
}

fn thread_ended() -> EmuError {
    EmuError::RadioStopped {
        reason: "its thread has ended".to_owned(),
    }
}
