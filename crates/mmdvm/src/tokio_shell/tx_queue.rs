// Portions of this file are derived from MMDVMHost by Jonathan Naylor
// G4KLX, Copyright (C) 2015-2026, licensed under GPL-2.0-or-later.
// See LICENSE for full attribution.

//! What waits until the modem has space for it: the frames of the program, and
//! an echo.
//!
//! The queue follows the buffers of `MMDVMHost/Modem.cpp:288-315` and their use
//! in `Modem.cpp:1049-1220`.

use std::collections::VecDeque;

use mmdvm_core::{Command, ModemMode};
use tokio::sync::mpsc;

/// Slots that a D-STAR header takes (`MMDVMHost/Modem.cpp:1053`).
pub(crate) const DSTAR_HEADER_SLOTS: u8 = 4;
/// Slots that a D-STAR voice frame takes (`MMDVMHost/Modem.cpp:1054`).
pub(crate) const DSTAR_DATA_SLOTS: u8 = 1;
/// Slots that the end of a transmission takes (`MMDVMHost/Modem.cpp:1055`).
pub(crate) const DSTAR_EOT_SLOTS: u8 = 1;

/// How many frames of the program can wait. It limits the memory when the modem
/// has no space.
pub(crate) const MAX_TX_QUEUE_FRAMES: usize = 64;

/// The queue is full, so the frame was not queued.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TxQueueFull;

impl std::fmt::Display for TxQueueFull {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TX queue is full ({MAX_TX_QUEUE_FRAMES} frames)")
    }
}

impl std::error::Error for TxQueueFull {}

/// A frame that waits to be sent.
#[derive(Debug, Clone)]
pub(crate) struct QueuedFrame {
    /// The command.
    pub(crate) command: Command,
    /// The payload.
    pub(crate) payload: Vec<u8>,
    /// How many slots of the modem it takes.
    pub(crate) slots_required: u8,
    /// The mode that it belongs to.
    pub(crate) mode: ModemMode,
}

impl QueuedFrame {
    /// Make a D-STAR header.
    fn dstar_header(bytes: [u8; 41]) -> Self {
        Self {
            command: Command::DSTAR_HEADER,
            payload: bytes.to_vec(),
            slots_required: DSTAR_HEADER_SLOTS,
            mode: ModemMode::Dstar,
        }
    }

    /// Make a D-STAR voice frame.
    fn dstar_data(bytes: [u8; 12]) -> Self {
        Self {
            command: Command::DSTAR_DATA,
            payload: bytes.to_vec(),
            slots_required: DSTAR_DATA_SLOTS,
            mode: ModemMode::Dstar,
        }
    }

    /// Make the end of a D-STAR transmission.
    const fn dstar_eot() -> Self {
        Self {
            command: Command::DSTAR_EOT,
            payload: Vec::new(),
            slots_required: DSTAR_EOT_SLOTS,
            mode: ModemMode::Dstar,
        }
    }
}

/// The D-STAR frames that wait to be sent: those of the program, the oldest
/// first, and after them an echo.
///
/// The echo has a queue of its own and takes no place from the program. When
/// its header has been sent, its end follows in any case: after the last voice
/// frame, or at once when something else begins.
///
/// `MMDVMHost` has such a buffer for each mode. This crate sends only D-STAR.
#[derive(Debug, Default)]
pub(crate) struct TxQueue {
    dstar: VecDeque<QueuedFrame>,
    /// The header of the echo, until it is sent.
    echo_header: Option<[u8; 41]>,
    /// Where the voice of the echo comes from, until its end.
    echo_voice: Option<mpsc::Receiver<[u8; 12]>>,
    /// Whether an echo was cut short and its end is still to be sent.
    echo_end_due: bool,
    /// Whether the radio transmits. No echo begins then.
    receiving: bool,
}

impl TxQueue {
    /// Create an empty queue.
    pub(crate) const fn new() -> Self {
        Self {
            dstar: VecDeque::new(),
            echo_header: None,
            echo_voice: None,
            echo_end_due: false,
            receiving: false,
        }
    }

    /// Queue a D-STAR header of the program. It cuts an echo short.
    pub(crate) fn push_dstar_header(&mut self, bytes: [u8; 41]) -> Result<(), TxQueueFull> {
        self.cut_echo();
        self.push(QueuedFrame::dstar_header(bytes))
    }

    /// Queue a D-STAR voice frame of the program.
    pub(crate) fn push_dstar_data(&mut self, bytes: [u8; 12]) -> Result<(), TxQueueFull> {
        self.push(QueuedFrame::dstar_data(bytes))
    }

    /// Queue the end of a D-STAR transmission of the program.
    pub(crate) fn push_dstar_eot(&mut self) -> Result<(), TxQueueFull> {
        self.push(QueuedFrame::dstar_eot())
    }

    /// Take over an echo, unless the radio transmits.
    ///
    /// It ends when it is its turn and `voice` has no frame.
    #[cfg(feature = "dstar")]
    pub(crate) fn start_echo(&mut self, header: [u8; 41], voice: mpsc::Receiver<[u8; 12]>) {
        self.cut_echo();
        if !self.receiving {
            self.echo_header = Some(header);
            self.echo_voice = Some(voice);
        }
    }

    /// End the echo. If its header has been sent, its end is the next frame.
    pub(crate) fn cut_echo(&mut self) {
        let header_waits = self.echo_header.take().is_some();
        if self.echo_voice.take().is_some() && !header_waits {
            self.echo_end_due = true;
        }
    }

    /// Note whether the radio transmits. When it begins, it cuts an echo short.
    pub(crate) fn set_receiving(&mut self, receiving: bool) {
        self.receiving = receiving;
        if receiving {
            self.cut_echo();
        }
    }

    /// Queue a frame unless [`MAX_TX_QUEUE_FRAMES`] wait already.
    fn push(&mut self, frame: QueuedFrame) -> Result<(), TxQueueFull> {
        if self.dstar.len() >= MAX_TX_QUEUE_FRAMES {
            return Err(TxQueueFull);
        }
        self.dstar.push_back(frame);
        Ok(())
    }

    /// Take the next frame if the modem has more free slots than the frame needs.
    ///
    /// One slot always stays free, as in `MMDVMHost/Modem.cpp:1053-1055`.
    pub(crate) fn pop_if_space_allows(&mut self, dstar_space: u8) -> Option<QueuedFrame> {
        if self.echo_end_due {
            return if dstar_space > DSTAR_EOT_SLOTS {
                self.take_echo_end()
            } else {
                None
            };
        }
        if let Some(head) = self.dstar.front() {
            return if dstar_space > head.slots_required {
                self.dstar.pop_front()
            } else {
                None
            };
        }
        self.pop_echo(dstar_space)
    }

    /// Take the end of an echo that was cut short, before the task ends.
    ///
    /// The modem has space for it, because one slot always stays free.
    pub(crate) fn take_echo_end(&mut self) -> Option<QueuedFrame> {
        std::mem::take(&mut self.echo_end_due).then(QueuedFrame::dstar_eot)
    }

    /// Take the next frame of the echo if the modem has space for it.
    fn pop_echo(&mut self, dstar_space: u8) -> Option<QueuedFrame> {
        let voice = self.echo_voice.as_mut()?;
        if self.echo_header.is_some() {
            return if dstar_space > DSTAR_HEADER_SLOTS {
                self.echo_header.take().map(QueuedFrame::dstar_header)
            } else {
                None
            };
        }
        // A voice frame and the end take the same space.
        if dstar_space <= DSTAR_DATA_SLOTS {
            return None;
        }
        if let Ok(bytes) = voice.try_recv() {
            Some(QueuedFrame::dstar_data(bytes))
        } else {
            self.echo_voice = None;
            Some(QueuedFrame::dstar_eot())
        }
    }

    /// Return whether no frame waits. The voice of an echo does not count.
    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Return how many frames wait. The voice of an echo does not count.
    pub(crate) fn len(&self) -> usize {
        self.dstar.len() + usize::from(self.echo_end_due)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn push_then_pop_with_space_returns_frame() -> TestResult {
        let mut q = TxQueue::new();
        q.push_dstar_header([0u8; 41])?;
        // Reference gating is strict `>`: a header (cost 4) drains
        // only when more than 4 slots are free (Modem.cpp:1053).
        let head = q
            .pop_if_space_allows(DSTAR_HEADER_SLOTS + 1)
            .ok_or("expected frame")?;
        assert_eq!(head.command, Command::DSTAR_HEADER);
        assert_eq!(head.slots_required, DSTAR_HEADER_SLOTS);
        assert_eq!(head.mode, ModemMode::Dstar);
        assert!(q.is_empty());
        Ok(())
    }

    #[test]
    fn pop_at_exact_slot_cost_returns_none() -> TestResult {
        // The reference always keeps one slot of margin: at exactly
        // the frame's cost the frame must stay queued.
        let mut q = TxQueue::new();
        q.push_dstar_header([0u8; 41])?;
        assert!(q.pop_if_space_allows(DSTAR_HEADER_SLOTS).is_none());
        assert_eq!(q.len(), 1, "frame must stay enqueued");
        Ok(())
    }

    #[test]
    fn header_needs_more_than_4_data_more_than_1() -> TestResult {
        let mut q = TxQueue::new();
        q.push_dstar_header([0u8; 41])?;
        q.push_dstar_data([0u8; 12])?;

        // Header can't drain at 4 (strict `>`), drains at 5.
        assert!(q.pop_if_space_allows(4).is_none());
        let h = q.pop_if_space_allows(5).ok_or("expected header")?;
        assert_eq!(h.slots_required, 4);

        // Data can't drain at 1, drains at 2.
        assert!(q.pop_if_space_allows(1).is_none());
        let d = q.pop_if_space_allows(2).ok_or("expected data")?;
        assert_eq!(d.command, Command::DSTAR_DATA);
        Ok(())
    }

    #[test]
    fn eot_needs_more_than_1_slot() -> TestResult {
        let mut q = TxQueue::new();
        q.push_dstar_eot()?;
        assert!(q.pop_if_space_allows(1).is_none());
        let eot = q.pop_if_space_allows(2).ok_or("expected eot")?;
        assert_eq!(eot.command, Command::DSTAR_EOT);
        assert_eq!(eot.payload, Vec::<u8>::new());
        Ok(())
    }

    #[test]
    fn queue_caps_at_max_frames() -> TestResult {
        let mut q = TxQueue::new();
        for _ in 0..MAX_TX_QUEUE_FRAMES {
            q.push_dstar_data([0u8; 12])
                .map_err(|e| format!("premature TxQueueFull: {e}"))?;
        }
        assert!(
            q.push_dstar_data([0u8; 12]).is_err(),
            "push beyond MAX_TX_QUEUE_FRAMES must be rejected"
        );
        Ok(())
    }

    #[test]
    fn fifo_order_preserved() -> TestResult {
        let mut q = TxQueue::new();
        q.push_dstar_header([1u8; 41])?;
        q.push_dstar_data([2u8; 12])?;
        q.push_dstar_data([3u8; 12])?;
        q.push_dstar_eot()?;

        // Large space so every pop succeeds.
        let f1 = q.pop_if_space_allows(255).ok_or("f1")?;
        assert_eq!(f1.command, Command::DSTAR_HEADER);
        assert_eq!(f1.payload.first().copied(), Some(1));
        let f2 = q.pop_if_space_allows(255).ok_or("f2")?;
        assert_eq!(f2.command, Command::DSTAR_DATA);
        assert_eq!(f2.payload.first().copied(), Some(2));
        let f3 = q.pop_if_space_allows(255).ok_or("f3")?;
        assert_eq!(f3.command, Command::DSTAR_DATA);
        assert_eq!(f3.payload.first().copied(), Some(3));
        let f4 = q.pop_if_space_allows(255).ok_or("f4")?;
        assert_eq!(f4.command, Command::DSTAR_EOT);
        assert!(q.is_empty());
        Ok(())
    }

    #[cfg(feature = "dstar")]
    mod echo {
        use super::*;

        const HEADER: Command = Command::DSTAR_HEADER;
        const VOICE: Command = Command::DSTAR_DATA;
        const END: Command = Command::DSTAR_EOT;

        /// The two ends of a queue for voice frames.
        type Voice = (mpsc::Sender<[u8; 12]>, mpsc::Receiver<[u8; 12]>);

        /// Make a queue with this many voice frames, numbered from 0.
        fn voice(frames: u8) -> Result<Voice, Box<dyn std::error::Error>> {
            let (sender, receiver) = mpsc::channel(8);
            for number in 0..frames {
                sender.try_send([number; 12])?;
            }
            Ok((sender, receiver))
        }

        /// Take all frames that are left, and return their commands.
        fn commands(queue: &mut TxQueue) -> Vec<Command> {
            std::iter::from_fn(|| queue.pop_if_space_allows(255))
                .map(|frame| frame.command)
                .collect()
        }

        #[test]
        fn it_is_sent_whole_with_one_end() -> TestResult {
            let mut queue = TxQueue::new();
            let (sender, receiver) = voice(3)?;
            drop(sender);
            queue.start_echo([9; 41], receiver);
            let sent: Vec<_> = std::iter::from_fn(|| queue.pop_if_space_allows(255))
                .map(|frame| (frame.command, frame.payload))
                .collect();
            assert_eq!(
                sent,
                [
                    (HEADER, vec![9; 41]),
                    (VOICE, vec![0; 12]),
                    (VOICE, vec![1; 12]),
                    (VOICE, vec![2; 12]),
                    (END, Vec::new()),
                ],
                "the frames in their order, and nothing after the end"
            );
            Ok(())
        }

        #[test]
        fn it_needs_the_same_space_as_other_frames() -> TestResult {
            let mut queue = TxQueue::new();
            let (sender, receiver) = voice(1)?;
            drop(sender);
            queue.start_echo([9; 41], receiver);
            for (space, command) in [(5, HEADER), (2, VOICE), (2, END)] {
                let early = queue.pop_if_space_allows(space - 1);
                assert!(early.is_none(), "{command} with less space: {early:?}");
                let frame = queue.pop_if_space_allows(space).ok_or("no frame")?;
                assert_eq!(frame.command, command, "with {space} free slots");
            }
            Ok(())
        }

        #[test]
        fn it_ends_when_no_voice_comes_in_time() -> TestResult {
            let mut queue = TxQueue::new();
            let (sender, receiver) = voice(1)?;
            queue.start_echo([9; 41], receiver);
            assert_eq!(commands(&mut queue), [HEADER, VOICE, END], "one end");
            assert!(sender.is_closed(), "voice that comes later is refused");
            Ok(())
        }

        #[test]
        fn a_header_of_the_program_cuts_it_short() -> TestResult {
            let mut queue = TxQueue::new();
            let (sender, receiver) = voice(8)?;
            queue.start_echo([9; 41], receiver);
            let _header = queue.pop_if_space_allows(255);
            let _voice = queue.pop_if_space_allows(255);
            queue.push_dstar_header([1; 41])?;
            assert!(sender.is_closed(), "no more voice is taken");
            assert_eq!(queue.len(), 2, "the end and the header wait");
            assert!(
                queue.pop_if_space_allows(1).is_none(),
                "the end needs space, too"
            );
            assert_eq!(
                commands(&mut queue),
                [END, HEADER],
                "the end of the echo is first"
            );
            Ok(())
        }

        #[test]
        fn the_radio_cuts_it_short_and_keeps_the_next_one_away() -> TestResult {
            let mut queue = TxQueue::new();
            let (_sender, receiver) = voice(8)?;
            queue.start_echo([9; 41], receiver);
            let _header = queue.pop_if_space_allows(255);
            queue.set_receiving(true);
            assert_eq!(commands(&mut queue), [END], "only the end is left");

            let (sender, receiver) = voice(1)?;
            queue.start_echo([9; 41], receiver);
            assert!(sender.is_closed(), "refused while the radio transmits");
            assert_eq!(commands(&mut queue), [], "so nothing is sent");

            queue.set_receiving(false);
            let (_sender, receiver) = voice(1)?;
            queue.start_echo([9; 41], receiver);
            assert_eq!(commands(&mut queue), [HEADER, VOICE, END], "after it");
            Ok(())
        }

        #[test]
        fn it_leaves_no_end_without_its_header() -> TestResult {
            let mut queue = TxQueue::new();
            let (_sender, receiver) = voice(8)?;
            queue.start_echo([9; 41], receiver);
            queue.cut_echo();
            assert!(queue.is_empty(), "no end is due: {queue:?}");
            assert_eq!(commands(&mut queue), [], "nothing was begun");
            Ok(())
        }

        #[test]
        fn the_frames_of_the_program_go_first() -> TestResult {
            let mut queue = TxQueue::new();
            queue.push_dstar_header([1; 41])?;
            queue.push_dstar_eot()?;
            let (_sender, receiver) = voice(1)?;
            queue.start_echo([9; 41], receiver);
            assert_eq!(
                commands(&mut queue),
                [HEADER, END, HEADER, VOICE, END],
                "one transmission after the other"
            );
            Ok(())
        }
    }
}
