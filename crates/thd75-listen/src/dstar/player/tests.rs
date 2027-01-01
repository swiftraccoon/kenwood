//! Players that take the sound, take nothing, or have ended.

use std::sync::mpsc;

use super::*;
use cli_console::accessibility::check_output;

const FRAME: Audio = [7; 320];

/// Keeps what it gets.
struct Good(mpsc::Sender<Vec<u8>>);

impl Write for Good {
    fn write(&mut self, sound: &[u8]) -> io::Result<usize> {
        self.0.send(sound.to_vec()).map_err(io::Error::other)?;
        Ok(sound.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Keeps its pipe open and takes nothing, until the test is over.
struct Stuck(Receiver<()>);

impl Write for Stuck {
    fn write(&mut self, _sound: &[u8]) -> io::Result<usize> {
        let _over = self.0.recv();
        Err(io::ErrorKind::BrokenPipe.into())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Has ended, and tells of each write that fails.
struct Gone(mpsc::Sender<()>);

impl Write for Gone {
    fn write(&mut self, _sound: &[u8]) -> io::Result<usize> {
        self.0.send(()).map_err(io::Error::other)?;
        Err(io::ErrorKind::BrokenPipe.into())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Fill the queue, and return the error that this gives at last.
///
/// The thread can take one more frame than the queue has places.
fn error_of_a_full_queue(player: &mut Player) -> Result<String, Failure> {
    let refused = (0..=QUEUE + 1).find_map(|_| player.play(&FRAME).err());
    let error = refused.ok_or("the queue has no limit")?.to_string();
    check_output(&error)?;
    Ok(error)
}

/// Call `finish` in a thread, so that a test fails instead of waiting forever.
fn finish(player: Player, limit: Duration) -> Result<Result<(), Failure>, Failure> {
    let (done, result) = mpsc::channel();
    let _thread = std::thread::spawn(move || done.send(player.finish(limit)));
    result
        .recv_timeout(Duration::from_secs(20))
        .map_err(|_| "the program would wait for its player forever".into())
}

#[test]
fn every_frame_reaches_the_player() -> Result<(), Failure> {
    let (heard, sound) = mpsc::channel();
    let mut player = Player::start(Good(heard))?;
    let mut expected = Vec::new();
    for number in 0..20 {
        player.play(&[number; 320])?;
        expected.extend([number; 320]);
    }
    finish(player, LAST_FRAMES)??;
    assert_eq!(sound.iter().flatten().collect::<Vec<u8>>(), expected);
    Ok(())
}

#[test]
fn a_player_that_takes_no_sound_does_not_keep_the_program() -> Result<(), Failure> {
    let (_test, over) = mpsc::channel();
    let mut player = Player::start(Stuck(over))?;
    assert_eq!(error_of_a_full_queue(&mut player)?, STALLED);
    // The error is known, so there is nothing to wait for, whatever the limit is.
    finish(player, Duration::from_secs(3600))??;
    Ok(())
}

#[test]
fn a_player_that_leaves_the_last_frames_is_an_error() -> Result<(), Failure> {
    let (_test, over) = mpsc::channel();
    let mut player = Player::start(Stuck(over))?;
    player.play(&FRAME)?;
    let end = finish(player, Duration::from_millis(50))?;
    let error = end.err().ok_or("a frame was lost without a word")?;
    assert_eq!(error.to_string(), STALLED);
    Ok(())
}

#[test]
fn a_player_that_has_ended_is_named_once() -> Result<(), Failure> {
    const ENDED: &str = "Audio output failed: broken pipe. Check the player.";
    // While frames are played.
    let (writes, written) = mpsc::channel();
    let mut player = Player::start(Gone(writes))?;
    player.play(&FRAME)?;
    written.recv()?;
    assert!(written.recv().is_err(), "the thread ends after the error");
    assert_eq!(error_of_a_full_queue(&mut player)?, ENDED);
    finish(player, LAST_FRAMES)??;

    // With the last frame.
    let (writes, _written) = mpsc::channel();
    let mut player = Player::start(Gone(writes))?;
    player.play(&FRAME)?;
    let end = finish(player, LAST_FRAMES)?;
    assert_eq!(end.err().ok_or("no error")?.to_string(), ENDED);
    Ok(())
}
