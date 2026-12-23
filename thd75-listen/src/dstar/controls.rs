//! The list of reflectors, and the commands of `--controls`.

use std::io::{self, BufRead};
use std::sync::mpsc;
use std::time::Duration;

use cli_console::{aeprintln, aprintln};
use dstar_gateway::auth::AuthClient;
use dstar_gateway_core::RoutingCallsign;
use tokio::time::Instant;

use super::{Audio, Failure, Receiver};

/// Command line of `--dstar-list`.
pub(crate) struct Directory {
    callsign: RoutingCallsign,
    prefix: String,
}

impl Directory {
    pub(super) fn parse(args: &[String]) -> Result<Self, Failure> {
        let [_, user, rest @ ..] = args else {
            return Err("Use --dstar-list CALLSIGN [PREFIX].".into());
        };
        let prefix = match rest {
            [] => String::from("REF"),
            [prefix] if valid_prefix(prefix) => prefix.to_ascii_uppercase(),
            _ => return Err("Supply REF and up to three digits.".into()),
        };
        let callsign = user.parse()?;
        Ok(Self { callsign, prefix })
    }

    /// Log in and print the names and addresses of the reflectors.
    pub(super) fn print(&self) -> Result<(), Failure> {
        let hosts = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(AuthClient::new().authenticate(self.callsign.into()))?;
        let mut entries = hosts
            .iter()
            .filter(|entry| {
                let name = entry.name.as_str();
                name.len() == 6 && valid_prefix(name) && name.starts_with(&self.prefix)
            })
            .peekable();
        if entries.peek().is_none() {
            return Err("No matching reflectors in the DPlus directory.".into());
        }
        for entry in entries {
            aprintln!("{} {}", entry.name, entry.endpoint);
        }
        Ok(())
    }
}

/// Whether this is `REF` with up to three digits, in capital or small letters.
fn valid_prefix(value: &str) -> bool {
    value
        .to_ascii_uppercase()
        .strip_prefix("REF")
        .is_some_and(|s| s.len() <= 3 && s.bytes().all(|b| b.is_ascii_digit()))
}

/// Take `--controls` and `--history` from the end, in any order.
pub(super) fn options(args: &mut Vec<String>) -> (bool, bool) {
    let mut interactive = false;
    let mut history = false;
    while let Some(flag) = args.last() {
        match flag.as_str() {
            "--controls" if !interactive => interactive = true,
            "--history" if !history => history = true,
            _ => break,
        }
        let _flag = args.pop();
    }
    (interactive, history)
}

/// Print the last calls with the number of their frames.
pub(super) fn history(receiver: &Receiver) {
    if receiver.history.is_empty() {
        aeprintln!("No stations heard.");
    }
    for (origin, frames) in &receiver.history {
        let name = origin.text().unwrap_or("unknown");
        aeprintln!("Heard {name}. {frames} voice frames.");
    }
}

/// Volume in percent. 50 halves the samples, unlike the volume for the IF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Volume(u8);

impl Volume {
    /// Read `volume` with a number from 0 to 100.
    fn parse(line: &str) -> Option<Self> {
        let level = line.strip_prefix("volume ")?.parse::<u8>().ok()?;
        (level <= 100).then_some(Self(level))
    }

    fn apply(self, audio: &mut Audio) {
        if self.0 == 100 {
            return;
        }
        for bytes in audio.as_chunks_mut::<2>().0 {
            let original = i32::from(i16::from_le_bytes(*bytes));
            let scaled = original * i32::from(self.0) / 100;
            let Ok(sample) = i16::try_from(scaled) else {
                unreachable!("attenuation preserves i16 range");
            };
            *bytes = sample.to_le_bytes();
        }
    }
}

/// Commands that a person types while a reflector plays.
pub(super) struct Controls {
    input: Option<mpsc::Receiver<String>>,
    volume: Volume,
    muted: bool,
}

const HELP: &str = "Enter volume 0 to 100, mute, unmute, history or stop.";

impl Controls {
    /// Start to read stdin if `interactive` is true.
    pub(super) fn new(interactive: bool) -> Result<Self, Failure> {
        let input = if interactive {
            let (tx, rx) = mpsc::sync_channel(8);
            aeprintln!("{HELP}");
            // Nobody waits for this thread: it can block in a read until the
            // process ends.
            let _reader = std::thread::Builder::new()
                .name("dstar-controls".into())
                .spawn(move || {
                    for line in io::stdin().lock().lines().map_while(Result::ok) {
                        if tx.send(line).is_err() {
                            break;
                        }
                    }
                })?;
            Some(rx)
        } else {
            None
        };
        Ok(Self {
            input,
            volume: Volume(100),
            muted: false,
        })
    }

    /// When to look for the next command: after 100 ms, or at `end` if there are no
    /// commands.
    pub(super) fn deadline(&self, end: Instant) -> Instant {
        if self.input.is_some() {
            end.min(Instant::now() + Duration::from_millis(100))
        } else {
            end
        }
    }

    /// Do what the person has entered, and return whether to stop.
    pub(super) fn stop_requested(&mut self, receiver: &Receiver) -> bool {
        let Some(input) = &self.input else {
            return false;
        };
        for line in input.try_iter().take(8) {
            match line.trim() {
                "stop" => return true,
                "history" => history(receiver),
                "mute" => self.muted = true,
                "unmute" => self.muted = false,
                command => {
                    if let Some(level) = Volume::parse(command) {
                        self.volume = level;
                    } else {
                        aeprintln!("{HELP}");
                    }
                }
            }
        }
        false
    }

    /// Set the volume of a frame.
    pub(super) fn adjust(&self, audio: &mut Audio) {
        if self.muted {
            audio.fill(0);
        } else {
            self.volume.apply(audio);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dstar::tests::{header, voice};
    use cli_console::accessibility::check_output;

    #[test]
    fn volume_mute_and_stop_preserve_frame_boundaries() -> Result<(), Failure> {
        let (tx, rx) = mpsc::sync_channel(8);
        let mut controls = Controls::new(false)?;
        controls.input = Some(rx);
        let mut receiver = Receiver::default();
        for _ in 0..22 {
            receiver.start(&header());
            let _audio = receiver.decode(&voice().ambe).ok_or("missing frame")?;
        }
        assert_eq!(receiver.history.len(), 20);
        assert_eq!(receiver.history.back(), Some(&(header().my_call, 1)));
        let mut audio = [0; 320];
        for pair in audio.as_chunks_mut::<2>().0 {
            *pair = i16::MIN.to_le_bytes();
        }
        tx.send("volume 50".to_owned())?;
        tx.send("mute".to_owned())?;
        assert!(
            !controls.stop_requested(&receiver),
            "muting stopped the client"
        );
        let mut muted = audio;
        controls.adjust(&mut muted);
        assert_eq!(muted, [0; 320]);
        tx.send("unmute".to_owned())?;
        tx.send("stop".to_owned())?;
        assert!(controls.stop_requested(&receiver), "stop was ignored");
        controls.adjust(&mut audio);
        assert!(
            audio
                .as_chunks::<2>()
                .0
                .iter()
                .all(|p| i16::from_le_bytes(*p) == -16384),
            "volume changed"
        );
        assert!(Volume::parse("volume 101").is_none(), "above 100 percent");
        check_output(HELP)?;
        Ok(())
    }

    #[test]
    fn directory_only_matches_reflector_names() {
        for prefix in ["REF", "ref03", "REF030"] {
            assert!(valid_prefix(prefix), "{prefix}");
        }
        for prefix in ["", "REF030 C", "XRF030", "REF0000", "REF\n", "REFXY"] {
            assert!(!valid_prefix(prefix), "{prefix}");
        }
    }
}
