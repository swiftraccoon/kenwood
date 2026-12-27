//! The words of `dstar start` and `dstar probe`.

use std::error::Error;
use std::num::NonZeroU16;
use std::path::PathBuf;
use std::str::FromStr;

use clap::error::ErrorKind;
use clap::{ColorChoice, Parser, Subcommand};
use dstar_gateway::tokio_shell::LinkTarget;
use dstar_gateway_core::hosts::{HostAddress, HostEndpointError};
use dstar_gateway_core::{ClientProtocol, HostEndpoint, Module, ProtocolKind, RoutingCallsign};
use mmdvm::dstar::DstarModemConfig;

use super::session::{Reflector, Station};

/// The end of the help: what both commands need, and what they change.
const NEEDS_AND_CHANGES: &str = "\
Connect both USB ports of the radio to the computer, that of the main unit and that of the \
operation panel. One takes the commands, and the other one becomes the modem. Without --port the \
main unit takes the commands. To choose, put --port PATH in front of dstar.

When the radio is paired with the computer, one of its USB ports is enough. Put --bluetooth in \
front of dstar: the commands go over Bluetooth then, and the USB port becomes the modem.

The radio starts again when this begins and when it ends, which takes about half a minute each \
time, and longer over Bluetooth. The program sets the DV Gateway Mode (Menu 650), the TERM Mode \
(Menu 670) and the interface of the modem (Menu 986), and at the end it puts them back. If that \
fails, or if the program is killed, set Menu 650 to Off at the radio.";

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
/// To talk, set TO on band A of the radio to CQCQCQ, press PTT and speak. The
/// radio sends the callsign of Menu 651, and does not transmit without one. The
/// echo test in its reflector menu repeats what you say, also without a
/// reflector.
///
/// Type stop or press Ctrl-C to end the call and the link, and to put the radio
/// back.
#[derive(Debug, Parser)]
#[command(next_line_help = true, after_help = NEEDS_AND_CHANGES)]
struct StartWords {
    /// Your callsign, with which the program links.
    ///
    /// REF reflectors take only callsigns that are registered for D-STAR.
    #[arg(value_parser = callsign)]
    callsign: RoutingCallsign,

    /// Reflector and module, such as XRF012A.
    ///
    /// The name begins with REF, XRF, XLX or DCS. The program links from the
    /// module of your station that has the same letter, or from another one, such
    /// as module B with B:XRF012A.
    reflector: Option<LinkedModule>,

    /// Address of the reflector, such as xrf012.example.org or 192.0.2.7:30001.
    ///
    /// Only REF reflectors need none. The port is 20001 for REF, 30001 for XRF and
    /// XLX, and 30051 for DCS, unless you name another.
    #[arg(long, value_name = "HOST[:PORT]", requires = "reflector")]
    address: Option<Address>,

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
    Start(Station),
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
            let station = words
                .station()
                .map_err(|error| clap::Error::raw(ErrorKind::ValueValidation, error))?;
            Ok(Request {
                task: Task::Start(station),
                output: words.output,
            })
        }
        Words::Probe(words) => Ok(Request {
            task: Task::Probe,
            output: words.output,
        }),
    }
}

impl StartWords {
    /// The station, and the reflector with its address.
    fn station(&self) -> Result<Station, Box<dyn Error + Send + Sync>> {
        let modem = DstarModemConfig::new(&self.callsign.to_string())?.with_echo();
        let reflector = match self.reflector {
            Some(linked) => Some(Reflector {
                name: linked.reflector,
                target: LinkTarget {
                    protocol: ClientProtocol::for_reflector(linked.protocol, linked.reflector)?,
                    endpoint: self.endpoint(linked)?,
                    callsign: self.callsign,
                    local_module: linked.local_module,
                    reflector_module: linked.module,
                },
            }),
            None => None,
        };
        Ok(Station { modem, reflector })
    }

    /// Where the reflector listens.
    fn endpoint(&self, linked: LinkedModule) -> Result<HostEndpoint, Box<dyn Error + Send + Sync>> {
        let LinkedModule {
            reflector,
            protocol,
            ..
        } = linked;
        let Address { host, port } = match (&self.address, protocol) {
            (Some(address), _) => address.clone(),
            (None, ProtocolKind::DPlus) => {
                let name = reflector.to_string().to_ascii_lowercase();
                format!("{name}.dstargateway.org").parse()?
            }
            (None, ProtocolKind::DExtra | ProtocolKind::Dcs) => {
                return Err(format!(
                    "give the address of {reflector} with --address HOST: only the addresses of \
                     REF reflectors are known here"
                )
                .into());
            }
        };
        Ok(HostEndpoint {
            address: host,
            port: port.unwrap_or_else(|| protocol.default_port()),
        })
    }
}

/// Read a callsign in any letter case.
fn callsign(text: &str) -> Result<RoutingCallsign, &'static str> {
    text.to_ascii_uppercase()
        .parse()
        .ok()
        .filter(|_callsign| text.bytes().all(|byte| byte.is_ascii_alphanumeric()))
        .ok_or("a callsign has 1 to 7 letters and digits, such as N0CALL")
}

/// A module of a reflector, and the module of this station that links to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LinkedModule {
    reflector: RoutingCallsign,
    protocol: ProtocolKind,
    module: Module,
    local_module: Module,
}

impl LinkedModule {
    /// How many characters the name of a reflector has.
    const NAME_LEN: usize = 6;

    fn read(text: &str) -> Option<Self> {
        let (local_module, name) = text
            .split_once(':')
            .map_or((None, text), |(module, name)| (Some(module), name));
        let (reflector, module) = name.split_at_checked(Self::NAME_LEN)?;
        if !reflector.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
            return None;
        }
        let module = module.parse().ok()?;
        Some(Self {
            reflector: reflector.parse().ok()?,
            protocol: ProtocolKind::from_reflector_prefix(reflector)?,
            module,
            local_module: match local_module {
                Some(module) => module.parse().ok()?,
                None => module,
            },
        })
    }
}

/// Read `XRF012A` or `B:XRF012A`, in any letter case.
impl FromStr for LinkedModule {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::read(&text.to_ascii_uppercase()).ok_or(
            "it is the name of a reflector with the letter of its module, such as REF030C or \
             XRF012A, and B: in front links from module B",
        )
    }
}

/// The address of a reflector, without a port when it is the usual one.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Address {
    host: HostAddress,
    port: Option<NonZeroU16>,
}

impl FromStr for Address {
    type Err = HostEndpointError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if let Ok(host) = text.parse() {
            return Ok(Self { host, port: None });
        }
        let HostEndpoint { address, port } = text.parse()?;
        Ok(Self {
            host: address,
            port: Some(port),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn Error>>;

    fn read(words: &[&str]) -> Result<Request, clap::Error> {
        let words: Vec<String> = words.iter().map(ToString::to_string).collect();
        let arguments = arguments(&words)
            .ok_or_else(|| clap::Error::raw(ErrorKind::InvalidSubcommand, "no D-STAR command"))?;
        parse(&arguments)
    }

    /// The link that `dstar start` with these words makes.
    fn target(words: &[&str]) -> Result<LinkTarget, Box<dyn Error>> {
        let words: Vec<&str> = ["dstar", "start"].iter().chain(words).copied().collect();
        let Task::Start(station) = read(&words)?.task else {
            return Err("not a start".into());
        };
        Ok(station.reflector.ok_or("no reflector")?.target)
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
            let Task::Start(Station { reflector, .. }) = read(&words)?.task else {
                return Err("not a start".into());
            };
            let Reflector { name, target } = reflector.ok_or("no reflector")?;
            assert_eq!(name.to_string(), "REF030", "{words:?}");
            assert_eq!(target.callsign.to_string(), "N0CALL", "{words:?}");
        }
        for words in [vec![], vec!["status"], vec!["start", "dstar"], vec![""]] {
            let words: Vec<String> = words.into_iter().map(str::to_owned).collect();
            assert_eq!(arguments(&words), None, "{words:?}");
        }
        Ok(())
    }

    #[test]
    fn a_ref_reflector_needs_no_address() -> TestResult {
        let link = target(&["N0CALL", "REF030C"])?;
        assert_eq!(link.protocol, ClientProtocol::DPlus);
        assert_eq!(link.endpoint.to_string(), "ref030.dstargateway.org:20001");
        assert_eq!(
            (link.local_module, link.reflector_module),
            (Module::C, Module::C)
        );

        let link = target(&["N0CALL", "REF030C", "--address", "192.0.2.7"])?;
        assert_eq!(link.endpoint.to_string(), "192.0.2.7:20001");
        Ok(())
    }

    #[test]
    fn other_reflectors_need_an_address() -> TestResult {
        for reflector in ["XRF012A", "XLX307A", "DCS001A"] {
            let refused = target(&["N0CALL", reflector]).map(|_link| ());
            assert!(
                refused.as_ref().is_err_and(|error| {
                    let name = reflector.trim_end_matches('A');
                    let text = format!("give the address of {name} with --address HOST");
                    error.to_string().contains(&text)
                }),
                "{reflector}: {refused:?}"
            );
        }
        for (reflector, address, protocol, endpoint) in [
            (
                "XRF012A",
                "xrf012.example.org",
                ProtocolKind::DExtra,
                "xrf012.example.org:30001",
            ),
            (
                "XLX307A",
                "[2001:db8::7]",
                ProtocolKind::DExtra,
                "[2001:db8::7]:30001",
            ),
            (
                "DCS001A",
                "192.0.2.7:30052",
                ProtocolKind::Dcs,
                "192.0.2.7:30052",
            ),
        ] {
            let link = target(&["N0CALL", reflector, "--address", address])?;
            assert_eq!(link.protocol.kind(), protocol, "{reflector}");
            assert_eq!(link.endpoint.to_string(), endpoint, "{reflector}");
        }
        Ok(())
    }

    #[test]
    fn the_module_of_the_station_can_be_another_one() -> TestResult {
        let link = target(&["N0CALL", "b:ref030c"])?;
        assert_eq!(
            (link.local_module, link.reflector_module),
            (Module::B, Module::C)
        );
        Ok(())
    }

    #[test]
    fn a_station_alone_has_the_echo() -> TestResult {
        let Task::Start(station) = read(&["dstar", "start", "n0call"])?.task else {
            return Err("not a start".into());
        };
        assert!(station.reflector.is_none(), "{station:?}");
        assert_eq!(
            station.modem,
            DstarModemConfig::new("N0CALL")?.with_echo(),
            "the callsign is in capitals"
        );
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
            vec!["dstar", "start", "N0-CALL"],
            vec!["dstar", "start", ""],
            vec!["dstar", "start", "N0CALL", "REF030!"],
            vec!["dstar", "start", "N0CALL", "REF030"],
            vec!["dstar", "start", "N0CALL", "REF0301C"],
            vec!["dstar", "start", "N0CALL", "ABC030C"],
            vec!["dstar", "start", "N0CALL", "1:REF030C"],
            vec!["dstar", "start", "N0CALL", "R\u{c9}F030C"],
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
                vec!["CQCQCQ", "Ctrl-C", "--address", "XRF012A"],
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
