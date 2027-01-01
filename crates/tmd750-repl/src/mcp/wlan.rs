//! `mcp wlan`: WLAN off before the other commands, and on again after them.
//!
//! It uses [`TmD750`] and no backup. The other writes start from a backup, and
//! to read one takes longer than the radio is sure to answer with WLAN on. So
//! every other write and every backup asks the radio first and gives up with
//! [`refusal`]. Only a backup at the port of the main unit does not, unless it
//! has the start-up pictures, which the panel keeps.

#[cfg(test)]
pub(crate) mod fixture;

use std::num::NonZeroU32;

use clap::{Args, Subcommand};
use cli_console::aprintln;
use kenwood_tmd750::memory::MenuFieldId;
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::transport::{DEFAULT_BAUD, SerialCandidate};
use kenwood_tmd750::{Change, Profile, TmD750};

use crate::{AppResult, CommandError, end_signal};

/// Turn WLAN (Menu 710) off before the other commands, and on again.
///
/// With WLAN on, the radio can stop answering while its memory is read or
/// written. This command reads and writes nothing else, and so is done with the
/// memory in about a second. It needs no backup and makes none.
///
/// The radio stops receiving for that and starts again, once or twice.
/// Afterwards the command tells in which profiles it has changed WLAN.
#[derive(Debug, Args)]
pub(crate) struct WlanRequest {
    #[command(subcommand)]
    switch: Switch,
}

#[derive(Debug, Subcommand)]
enum Switch {
    /// Turn WLAN off in all profiles.
    Off,
    /// Turn WLAN on in the profiles that you name.
    On {
        /// Profiles, pm-off or pm1 to pm5, such as those that `mcp wlan off` told.
        #[arg(long, value_name = "PROFILE", required = true, num_args = 1..)]
        profile: Vec<Profile>,
    },
}

impl WlanRequest {
    pub(super) fn validate_endpoint_selection(&self, explicit_port: bool) -> AppResult<()> {
        if explicit_port {
            return Ok(());
        }
        let switch = match self.switch {
            Switch::Off => "off",
            Switch::On { .. } => "on",
        };
        Err(CommandError(format!(
            "mcp wlan {switch} requires an explicit --port before mcp"
        ))
        .into())
    }
}

/// Turn WLAN off or on at the USB port `endpoint`.
pub(super) async fn run(
    endpoint: &SerialCandidate,
    baud: NonZeroU32,
    request: &WlanRequest,
) -> AppResult<()> {
    if baud != DEFAULT_BAUD {
        return Err(CommandError(format!(
            "mcp wlan works at {DEFAULT_BAUD} baud only: leave --baud out"
        ))
        .into());
    }
    let mut radio = TmD750::at(&endpoint.path)?;
    radio.stop_when(end_signal::listen()?);
    aprintln!("Changing WLAN. The radio starts again once or twice, in half a minute each time.");
    let told = match &request.switch {
        Switch::Off => match radio.turn_wlan_off().await {
            Ok(profiles) => turned_off(&profiles),
            Err(error) => {
                let failure = not_turned_off(&error.to_string(), &error.undo());
                return Err(CommandError(failure).into());
            }
        },
        Switch::On { profile } => turned_on(&radio.turn_wlan_on(profile).await?),
    };
    aprintln!("{told}");
    Ok(())
}

/// Why a command gives up with WLAN on in `profile`, which is in use, and what
/// to do.
pub(super) fn refusal(profile: Profile) -> String {
    format!(
        "WLAN (Menu 710) is on in {profile}, and the operation panel can crash before this is \
         done; turn it off first, with mcp wlan off over USB or at the radio"
    )
}

/// Whether one of `pages` holds WLAN of a profile, so that `mcp wlan off` can
/// change it.
pub(super) fn is_in(pages: &[PageReplacement]) -> bool {
    let wlan = &MenuFieldId::IPNET_WIRELESS_LAN.field().descriptor;
    let mut places = Profile::ALL
        .into_iter()
        .filter_map(|profile| wlan.region(Some(profile)).ok());
    places.any(|place| {
        pages
            .iter()
            .any(|page| page.page().region().overlaps(place))
    })
}

/// What `mcp wlan off` has done, with the way back.
fn turned_off(profiles: &[Profile]) -> String {
    if profiles.is_empty() {
        return "WLAN was off in all profiles already.".to_owned();
    }
    format!(
        "WLAN is off in all profiles now. It was on in {}. To turn it on there again: {}",
        listed(profiles),
        way_back(profiles)
    )
}

/// What `mcp wlan on` has done.
fn turned_on(profiles: &[Profile]) -> String {
    if profiles.is_empty() {
        return "WLAN was on in these profiles already.".to_owned();
    }
    format!("WLAN is on in {} now.", listed(profiles))
}

/// Why `mcp wlan off` failed. When WLAN may be off in some profiles then,
/// `undo` turns it on there again, and this names them.
fn not_turned_off(error: &str, undo: &[Change]) -> String {
    let profiles: Vec<Profile> = undo.iter().filter_map(Change::profile).collect();
    if profiles.is_empty() {
        return error.to_owned();
    }
    format!(
        "{error}. WLAN was on in {} before. To turn it on there again: {}",
        listed(&profiles),
        way_back(&profiles)
    )
}

/// The profiles in a sentence, such as `PM Off, PM1 and PM3`.
fn listed(profiles: &[Profile]) -> String {
    let names: Vec<String> = profiles.iter().map(Profile::to_string).collect();
    match names.split_last() {
        Some((last, others)) if !others.is_empty() => {
            format!("{} and {last}", others.join(", "))
        }
        _ => names.concat(),
    }
}

/// The command that turns WLAN on in `profiles`.
fn way_back(profiles: &[Profile]) -> String {
    let mut command = "mcp wlan on --profile".to_owned();
    for profile in profiles {
        let word = profile.to_string().replace(' ', "-").to_ascii_lowercase();
        command.push(' ');
        command.push_str(&word);
    }
    command
}

#[cfg(test)]
mod tests {
    use kenwood_tmd750::Setting;

    use super::*;
    use crate::mcp::{McpCommand, parse, run_offline};

    type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

    fn request(line: &str) -> Result<McpCommand, clap::Error> {
        let words: Vec<String> = line.split(' ').map(str::to_owned).collect();
        parse(&words)
    }

    #[test]
    fn a_result_names_the_command_that_takes_it_back() -> TestResult {
        assert_eq!(turned_off(&[]), "WLAN was off in all profiles already.");
        assert_eq!(turned_on(&[]), "WLAN was on in these profiles already.");
        assert_eq!(turned_on(&[Profile::Pm1]), "WLAN is on in PM1 now.");
        let was_on = [Profile::PmOff, Profile::Pm3, Profile::Pm5];
        assert_eq!(
            turned_off(&was_on),
            "WLAN is off in all profiles now. It was on in PM Off, PM3 and PM5. To turn it on \
             there again: mcp wlan on --profile pm-off pm3 pm5"
        );
        let McpCommand::Wlan(WlanRequest {
            switch: Switch::On { profile },
        }) = request(&way_back(&was_on))?
        else {
            return Err("the command turns WLAN on".into());
        };
        assert_eq!(profile, was_on);
        Ok(())
    }

    #[test]
    fn a_failure_names_the_profiles_in_which_wlan_was_on() -> TestResult {
        assert_eq!(not_turned_off("no answer", &[]), "no answer");
        let on = Setting::Wlan.to("On")?;
        let undo = [Profile::PmOff, Profile::Pm3].map(|profile| on.clone().in_profile(profile));
        assert_eq!(
            not_turned_off("no answer", &undo),
            "no answer. WLAN was on in PM Off and PM3 before. To turn it on there again: \
             mcp wlan on --profile pm-off pm3"
        );
        Ok(())
    }

    #[tokio::test]
    async fn another_speed_is_refused_before_the_port_is_opened() -> TestResult {
        let endpoint = SerialCandidate {
            path: "/not/a/port".to_owned(),
            vid: None,
            pid: None,
        };
        let McpCommand::Wlan(request) = request("mcp wlan off")? else {
            return Err("the command turns WLAN off".into());
        };
        let speed = NonZeroU32::new(115_200).ok_or("no speed")?;
        let refused = run(&endpoint, speed, &request).await;
        assert_eq!(
            refused.map_err(|error| error.to_string()),
            Err("mcp wlan works at 9600 baud only: leave --baud out".to_owned())
        );
        Ok(())
    }

    #[test]
    fn wlan_needs_a_port_and_the_profiles_to_turn_it_on() -> TestResult {
        for line in ["mcp wlan off", "mcp wlan on --profile pm1"] {
            let request = request(line)?;
            assert!(run_offline(&request).is_none(), "{line}");
            assert!(request.validate_endpoint_selection(false).is_err());
            request.validate_endpoint_selection(true)?;
        }
        for line in ["mcp wlan", "mcp wlan on", "mcp wlan on --profile pm6"] {
            assert!(request(line).is_err(), "{line}");
        }
        Ok(())
    }
}
