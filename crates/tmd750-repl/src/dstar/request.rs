//! The words of `dstar start` and `dstar probe`.

use std::path::PathBuf;

use clap::error::ErrorKind;
use clap::{ColorChoice, Parser, Subcommand};
use dstar_station::{Reflector, ReflectorAddress, StationCallsign, StationConfig};

/// The end of the help: what both commands need, and what they change.
const NEEDS_AND_CHANGES: &str = "\
Connect both USB ports of the radio to the computer, that of the main unit and that of the \
operation panel. One takes the commands, and the other one becomes the modem. Without --port the \
main unit takes the commands. To choose, put --port PATH in front of dstar.

When the radio is paired with the computer, one of its USB ports is enough. Put --bluetooth in \
front of dstar: the commands go over Bluetooth then, and the USB port becomes the modem.

The radio starts again when this begins and when it ends, which takes about half a minute each \
time, and longer over Bluetooth. The program sets the DV Gateway Mode (Menu 650), the TERM Mode \
(Menu 670), the name of the modem (Menu 673) and its interface (Menu 986), and turns off APRS on \
band A. At the end it puts them back. If WLAN (Menu 710) is on, it can be off for some seconds \
meanwhile. If the settings are not put back, or if the program is killed, set Menu 650 to Off at \
the radio, and look at Menu 710.";

/// Use the radio as a D-STAR modem.
///
/// In DV Gateway Terminal Mode the radio exchanges its D-STAR calls with this
/// program instead of sending them over the air.
#[derive(Debug, Parser)]
#[command(name = "dstar", color = ColorChoice::Never, after_help = NEEDS_AND_CHANGES)]
struct DstarCli {
    #[command(subcommand)]
    command: Words,
}

// The help of a command is the documentation of its words: a comment on the
// variant would take its place.
#[derive(Debug, Subcommand)]
enum Words {
    Start(StartWords),
    Probe(ProbeWords),
}

/// Talk to a D-STAR reflector with the radio's microphone and speaker.
///
/// The program passes the voice on between the radio and the reflector, and
/// prints who talks. The radio sends nothing over the air meanwhile.
///
/// To talk, set the reflector menu of the radio to Use Reflector, press PTT and
/// speak. The radio sends the callsign of Menu 651, and does not transmit
/// without one. Echo Test in that menu repeats what you say, also without a
/// reflector. Before a start, mcp gateway-destination sets the menu, too.
///
/// To change the reflector, type link REF001C, or unlink to end the link. The
/// radio can do that, too, with the reflector menu.
///
/// Type stop or press Ctrl-C to end the call and the link, and to put the radio
/// back.
#[derive(Debug, Parser)]
#[command(next_line_help = true, after_help = NEEDS_AND_CHANGES)]
struct StartWords {
    /// Your callsign, with which the program links.
    ///
    /// REF reflectors take only callsigns that are registered for D-STAR.
    callsign: StationCallsign,

    /// Reflector and module, such as XRF012A.
    ///
    /// The name begins with REF, XRF, XLX or DCS. The program links from the
    /// module of your station that has the same letter, or from another one, such
    /// as module B with B:XRF012A.
    reflector: Option<Reflector>,

    /// Address of the reflector, such as xrf012.example.org or 192.0.2.7:30001.
    ///
    /// Only REF reflectors need none. The port is 20001 for REF, 30001 for XRF and
    /// XLX, and 30051 for DCS, unless you name another.
    #[arg(long, value_name = "HOST[:PORT]", requires = "reflector")]
    address: Option<ReflectorAddress>,

    /// New directory for backups of the radio [default: a new one below
    /// ./captures].
    #[arg(long, value_name = "NEW_DIRECTORY")]
    output: Option<PathBuf>,
}

/// Print the name and the status of the radio's D-STAR modem.
///
/// The program makes the radio a modem, asks it what it is and puts the radio
/// back. This shows whether dstar start will work.
#[derive(Debug, Parser)]
#[command(next_line_help = true, after_help = NEEDS_AND_CHANGES)]
struct ProbeWords {
    /// New directory for backups of the radio [default: a new one below
    /// ./captures].
    #[arg(long, value_name = "NEW_DIRECTORY")]
    output: Option<PathBuf>,
}

/// What the words ask for.
#[derive(Debug)]
pub(crate) struct Request {
    pub(super) task: Task,
    /// The directory of `--output`.
    pub(super) output: Option<PathBuf>,
}

/// One of the two commands.
#[derive(Debug)]
pub(super) enum Task {
    /// `dstar start`.
    Start {
        station: StationConfig,
        /// The reflector that it links to first, with an address.
        reflector: Option<Reflector>,
    },
    /// `dstar probe`.
    Probe,
}

/// The words of a D-STAR command, or `None` for another one.
///
/// The first argument can hold several words, or all of them. The name of the
/// command can have any letter case.
pub(crate) fn arguments(words: &[String]) -> Option<Vec<String>> {
    let (first, others) = words.split_first()?;
    let mut arguments: Vec<String> = first.split_ascii_whitespace().map(str::to_owned).collect();
    arguments.extend_from_slice(others);
    for name in arguments.iter_mut().take(2) {
        name.make_ascii_lowercase();
    }
    let is_dstar = matches!(
        arguments.first().map(String::as_str),
        Some("dstar" | "d-star")
    );
    is_dstar.then_some(arguments)
}

/// Read the words that [`arguments`] returned.
pub(crate) fn parse(arguments: &[String]) -> Result<Request, clap::Error> {
    match DstarCli::try_parse_from(arguments)?.command {
        Words::Start(words) => {
            let reflector = match (words.reflector, words.address) {
                (Some(reflector), Some(address)) => Some(reflector.at(address)),
                (reflector, _) => reflector,
            };
            if let Some(reflector) = &reflector
                && reflector.endpoint().is_none()
            {
                let error = format!(
                    "give the address of {reflector} with --address HOST: only the addresses of \
                     REF reflectors are known here"
                );
                return Err(clap::Error::raw(ErrorKind::ValueValidation, error));
            }
            Ok(Request {
                task: Task::Start {
                    station: StationConfig::new(words.callsign),
                    reflector,
                },
                output: words.output,
            })
        }
        Words::Probe(words) => Ok(Request {
            task: Task::Probe,
            output: words.output,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn read(words: &[&str]) -> Result<Request, clap::Error> {
        let words: Vec<String> = words.iter().map(ToString::to_string).collect();
        let arguments = arguments(&words)
            .ok_or_else(|| clap::Error::raw(ErrorKind::InvalidSubcommand, "no D-STAR command"))?;
        parse(&arguments)
    }

    /// A callsign, and a reflector with the place where it listens.
    type Started = (String, Option<[String; 2]>);

    /// What a `dstar start` begins with.
    fn started(words: &[&str]) -> Result<Started, Box<dyn std::error::Error>> {
        let Task::Start { station, reflector } = read(words)?.task else {
            return Err("not a start".into());
        };
        let reflector = match reflector {
            Some(reflector) => {
                let endpoint = reflector.endpoint().ok_or("no address")?;
                Some([reflector.to_string(), endpoint.to_string()])
            }
            None => None,
        };
        Ok((station.callsign.to_string(), reflector))
    }

    #[test]
    fn the_words_can_be_quoted_and_the_command_can_be_in_capitals() -> TestResult {
        for words in [
            vec!["dstar", "start", "N0CALL", "REF030C"],
            vec!["d-star", "start", "N0CALL", "REF030C"],
            vec!["D-STAR", "START", "n0call", "ref030c"],
            vec!["dstar start N0CALL REF030C"],
            vec!["dstar start", "N0CALL", "REF030C"],
        ] {
            let (callsign, reflector) = started(&words)?;
            assert_eq!(callsign, "N0CALL", "{words:?}");
            let expected = ["REF030C", "ref030.dstargateway.org:20001"].map(str::to_owned);
            assert_eq!(reflector, Some(expected), "{words:?}");
        }
        for words in [vec![], vec!["status"], vec!["start", "dstar"], vec![""]] {
            let words: Vec<String> = words.into_iter().map(str::to_owned).collect();
            assert_eq!(arguments(&words), None, "{words:?}");
        }
        Ok(())
    }

    #[test]
    fn a_reflector_can_need_an_address() -> TestResult {
        let words = ["dstar", "start", "N0CALL", "b:xrf012a"];
        let refused = started(&words);
        assert!(
            refused.as_ref().is_err_and(|error| {
                let text = error.to_string();
                text.contains("give the address of B:XRF012A with --address HOST")
            }),
            "{refused:?}"
        );
        let address = ["--address", "xrf012.example.org"];
        let (_callsign, reflector) = started(&[&words[..], &address].concat())?;
        let expected = ["B:XRF012A", "xrf012.example.org:30001"].map(str::to_owned);
        assert_eq!(reflector, Some(expected));
        Ok(())
    }

    #[test]
    fn a_station_alone_has_the_echo() -> TestResult {
        let Task::Start { station, reflector } = read(&["dstar", "start", "n0call"])?.task else {
            return Err("not a start".into());
        };
        assert_eq!(reflector, None);
        assert!(station.echo, "{station:?}");
        Ok(())
    }

    #[test]
    fn both_commands_take_a_directory() -> TestResult {
        for words in [vec!["dstar", "start", "N0CALL"], vec!["dstar", "probe"]] {
            assert_eq!(read(&words)?.output, None);
            let words = [words, vec!["--output", "evening"]].concat();
            assert_eq!(read(&words)?.output, Some(PathBuf::from("evening")));
        }
        Ok(())
    }

    #[test]
    fn wrong_words_are_refused_before_anything_runs() {
        for words in [
            vec!["dstar"],
            vec!["dstar", "terminal"],
            vec!["dstar", "start"],
            vec!["dstar", "start", "INVALIDCALLSIGN"],
            vec!["dstar", "start", "N0CALL C"],
            vec!["dstar", "start", ""],
            vec!["dstar", "start", "N0CALL", "REF030"],
            vec!["dstar", "start", "N0CALL", "REF030C", "extra"],
            vec!["dstar", "start", "N0CALL", "--address", "192.0.2.7"],
            vec!["dstar", "start", "N0CALL", "REF030C", "--address", "a:0"],
            vec!["dstar", "start", "N0CALL", "REF030C", "--address", ""],
            vec!["dstar", "probe", "N0CALL"],
            vec!["dstar", "probe", "--force"],
        ] {
            let refused = read(&words).map(|_request| ());
            assert!(
                refused.as_ref().is_err_and(clap::Error::use_stderr),
                "{words:?}: {refused:?}"
            );
        }
    }

    #[test]
    fn the_help_says_what_is_needed_and_what_is_changed() {
        for (words, texts) in [
            (vec!["dstar", "--help"], vec!["start", "probe"]),
            (
                vec!["dstar", "start", "--help"],
                vec![
                    "Use Reflector",
                    "Ctrl-C",
                    "--address",
                    "XRF012A",
                    "unlink",
                    "mcp gateway-destination",
                ],
            ),
            (vec!["dstar", "probe", "--help"], vec!["dstar start"]),
        ] {
            let shown = read(&words).map(|_request| ());
            let shown = shown.err().map_or_else(String::new, |help| {
                assert_eq!(help.kind(), ErrorKind::DisplayHelp, "{words:?}");
                help.to_string()
            });
            let always = [
                "both USB ports",
                "--bluetooth",
                "Menu 650",
                "Off at the radio",
            ];
            for text in texts.into_iter().chain(always) {
                assert!(shown.contains(text), "{words:?} lacks {text}: {shown}");
            }
        }
    }
}
