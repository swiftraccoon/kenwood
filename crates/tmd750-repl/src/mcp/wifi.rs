//! View and edit one of the saved Wi-Fi networks (Menu 711).

use std::io::{self, IsTerminal, Read};
use std::path::PathBuf;
use std::str::FromStr;

use clap::{Args, Parser, Subcommand, ValueEnum};
use cli_console::aprintln;
use kenwood_tmd750::MemoryPart;
use kenwood_tmd750::memory::{
    ACCESS_POINT_LIST_ENTRIES, AccessPoint, AccessPointError, AccessPointList, AccessPointSecurity,
};
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::transport::SerialCandidate;
use serde_json::{Map, Value};

use super::page_apply::{self, PagePlan, PlanKind};
use super::snapshot::Snapshot;
use crate::{AppResult, CommandError};

/// List and edit saved Wi-Fi networks (Menu 711).
///
/// Use a USB report from `mcp backup --access-points`. The backup, transcripts
/// and write journal contain plaintext passwords. Keep these files private.
/// List and preview show network names and hide passwords.
#[derive(Debug, Parser)]
pub(crate) struct WifiRequest {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Show all seven slots without opening a radio.
    List(Source),
    /// Show the slot before and after the edit without opening a radio.
    Preview(Edit),
    /// Check all seven slots and write the changed page over USB.
    #[command(after_help = super::WRITE_HELP)]
    Apply(ApplyRequest),
}

#[derive(Debug, Args)]
struct Source {
    /// The `report.json` of a USB backup made with --access-points.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
}

#[derive(Debug, Clone, Copy)]
struct Slot(usize);

impl FromStr for Slot {
    type Err = CommandError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.parse::<usize>()
            .ok()
            .filter(|&index| index < ACCESS_POINT_LIST_ENTRIES)
            .map(Self)
            .ok_or_else(|| CommandError("a Wi-Fi slot is 0 to 6".to_owned()))
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum Security {
    /// WPA2-PSK.
    Wpa2,
    /// WPA2-PSK or WPA3-SAE.
    Mixed,
    /// WPA3-SAE.
    Wpa3,
    /// No password. Removes any stored password.
    Open,
}

impl From<Security> for AccessPointSecurity {
    fn from(value: Security) -> Self {
        match value {
            Security::Wpa2 => Self::Wpa2Psk,
            Security::Mixed => Self::WpaPskSae,
            Security::Wpa3 => Self::Sae,
            Security::Open => Self::Open,
        }
    }
}

#[derive(Debug, Args)]
#[command(next_line_help = true)]
struct Edit {
    #[command(flatten)]
    source: Source,
    /// Network slot, 0 to 6.
    #[arg(long)]
    slot: Slot,
    /// New name. Changing the name requires --security and, unless open,
    /// --password-stdin.
    #[arg(long)]
    ssid: Option<String>,
    /// Network security. Use open to remove the stored password.
    #[arg(long, value_enum)]
    security: Option<Security>,
    /// Read the password from standard input, which must come from a file or a
    /// pipe: one line of 1 to 64 printable ASCII characters. Spaces belong to the
    /// password. With wpa2 it has 8 to 63 characters or is a key of 64 hexadecimal
    /// digits. Alone with --slot, this changes only the password.
    #[arg(long)]
    password_stdin: bool,
    /// Whether the radio connects to this network by itself, as Auto Reconnect in
    /// Menu 711. A new network starts with on.
    #[arg(long, value_name = "on|off", value_parser = crate::cat::parse_switch)]
    auto_reconnect: Option<bool>,
    /// Remove the network, including its password.
    #[arg(long, conflicts_with_all = ["ssid", "security", "password_stdin", "auto_reconnect"])]
    clear: bool,
}

#[derive(Debug, Args)]
#[command(next_line_help = true)]
struct ApplyRequest {
    #[command(flatten)]
    edit: Edit,
    /// Confirm that the radio is to be written. Required.
    #[arg(long, required = true)]
    apply: bool,
    /// New private directory for the journal, report and transcripts.
    #[arg(long, value_name = "NEW_DIR")]
    output: Option<PathBuf>,
}

fn refuse(message: &str) -> CommandError {
    CommandError(message.to_owned())
}

fn read_password(reader: impl Read) -> AppResult<String> {
    // Two bytes for CRLF and one to detect overlong input.
    let limit = u64::try_from(AccessPoint::MAX_PASSWORD_BYTES)? + 3;
    let mut bytes = Vec::new();
    let _read = reader.take(limit).read_to_end(&mut bytes)?;
    let line = bytes
        .strip_suffix(b"\r\n")
        .or_else(|| bytes.strip_suffix(b"\n"))
        .unwrap_or(&bytes);
    if line.is_empty()
        || line.len() > AccessPoint::MAX_PASSWORD_BYTES
        || !line.iter().all(|byte| (b' '..=b'~').contains(byte))
    {
        return Err(refuse("supply one password of 1 to 64 printable ASCII bytes").into());
    }
    Ok(std::str::from_utf8(line)?.to_owned())
}

/// The slot in words, without a password.
fn summary(networks: &AccessPointList, slot: usize) -> String {
    let Some(network) = networks.get(slot) else {
        let reason = networks.unreadable().find_map(|error| match error {
            AccessPointError::Entry { slot: of, source } if of == slot => Some(source),
            _ => None,
        });
        return reason.map_or_else(
            || "empty".to_owned(),
            |reason| format!("cannot be read: {reason}"),
        );
    };
    let security = match network.security() {
        AccessPointSecurity::Wpa2Psk => "wpa2",
        AccessPointSecurity::WpaPskSae => "mixed",
        AccessPointSecurity::Sae => "wpa3",
        AccessPointSecurity::Open => "open",
    };
    let switch = if network.auto_reconnect() {
        "on"
    } else {
        "off"
    };
    format!("{:?} {security}, Auto Reconnect {switch}", network.ssid())
}

#[derive(Debug)]
struct Prepared {
    before: AccessPointList,
    after: AccessPointList,
    pages: Vec<PageReplacement>,
}

impl Prepared {
    fn print(&self, Slot(slot): Slot) {
        aprintln!("Slot {slot} in backup  {}", summary(&self.before, slot));
        aprintln!("Slot {slot} planned    {}", summary(&self.after, slot));
        let lists = [&self.before, &self.after];
        let [before, after] =
            lists.map(|networks| networks.get(slot).map_or("", AccessPoint::password));
        if before != after {
            aprintln!("The plan changes the password.");
        }
        if !self.changed() {
            aprintln!("No change.");
        }
    }

    fn changed(&self) -> bool {
        self.pages.iter().any(|page| !page.is_noop())
    }
}

impl Edit {
    fn prepare(&self, snapshot: &Snapshot, input: impl Read) -> AppResult<Prepared> {
        let memory = snapshot.configuration();
        let before = AccessPointList::read(memory)?;
        let mut after = before.clone();
        let slot = self.slot.0;
        if self.clear {
            after.clear(slot)?;
        } else {
            after.set(slot, self.network(before.get(slot), input)?)?;
        }
        let mut changed = memory.clone();
        after.store(&mut changed)?;
        let pages = memory.guarded_replacements(&changed, MemoryPart::AccessPoints.pages())?;
        Ok(Prepared {
            before,
            after,
            pages,
        })
    }

    /// The network after the edit of `old`. Without `old`, the slot is empty or
    /// cannot be read, and gets a new network.
    fn network(&self, old: Option<&AccessPoint>, input: impl Read) -> AppResult<AccessPoint> {
        if self.ssid.is_none()
            && self.security.is_none()
            && !self.password_stdin
            && self.auto_reconnect.is_none()
        {
            return Err(refuse("choose a Wi-Fi edit or --clear").into());
        }
        let renamed = self.ssid.is_some() && self.ssid != old.map(AccessPoint::ssid);
        if renamed && self.security.is_none() {
            return Err(refuse("choose --security for the new SSID").into());
        }
        let mut network = match (old, &self.ssid) {
            (Some(old), None) => old.clone(),
            (Some(old), Some(name)) => {
                let mut network = old.clone();
                network.set_ssid(name)?;
                network
            }
            (None, Some(name)) => AccessPoint::new(name, AccessPointSecurity::Open, "")?,
            (None, None) => {
                return Err(refuse("the slot has no network; supply --ssid and --security").into());
            }
        };
        let before = network.security();
        let security = self.security.map_or(before, AccessPointSecurity::from);
        if security == AccessPointSecurity::Open {
            if self.password_stdin {
                return Err(refuse("an open network takes no password").into());
            }
            if self.security.is_some() {
                network.set_security(security, "")?;
            }
        } else if self.password_stdin {
            network.set_security(security, &read_password(input)?)?;
        } else if renamed || before == AccessPointSecurity::Open || network.password().is_empty() {
            return Err(refuse("supply --password-stdin for a secured network").into());
        } else if security != before {
            let password = network.password().to_owned();
            network.set_security(security, &password)?;
        }
        if let Some(on) = self.auto_reconnect {
            network.set_auto_reconnect(on);
        }
        Ok(network)
    }

    fn load(&self) -> AppResult<(Snapshot, Prepared)> {
        let snapshot = Snapshot::load_wifi(&self.source.backup)?;
        let stdin = io::stdin();
        if self.password_stdin && stdin.is_terminal() {
            return Err(refuse("redirect password input from a private file or pipe").into());
        }
        let prepared = self.prepare(&snapshot, stdin.lock())?;
        prepared.print(self.slot);
        Ok((snapshot, prepared))
    }
}

impl WifiRequest {
    pub(super) fn validate_endpoint_selection(&self, explicit_port: bool) -> AppResult<()> {
        if matches!(self.command, Command::Apply(_)) && !explicit_port {
            return Err(refuse("mcp wifi apply requires an explicit --port before mcp").into());
        }
        Ok(())
    }
}

fn list(source: &Source) -> AppResult<()> {
    let snapshot = Snapshot::load_wifi(&source.backup)?;
    let networks = AccessPointList::read(snapshot.configuration())?;
    for slot in 0..ACCESS_POINT_LIST_ENTRIES {
        aprintln!("{slot}  {}", summary(&networks, slot));
    }
    Ok(())
}

pub(super) fn run_offline(request: &WifiRequest) -> Option<AppResult<()>> {
    match &request.command {
        Command::List(source) => Some(list(source)),
        Command::Preview(edit) => Some(edit.load().map(|_| ())),
        Command::Apply(_) => None,
    }
}

pub(super) async fn run_selected(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &WifiRequest,
) -> AppResult<()> {
    let Command::Apply(apply) = &request.command else {
        return run_offline(request).ok_or_else(|| refuse("choose a Wi-Fi command"))?;
    };
    page_apply::admit_usb(endpoint, baud, PlanKind::Wifi)?;
    let (snapshot, prepared) = apply.edit.load()?;
    if !prepared.changed() {
        return Err(refuse("the backup already holds this network. Nothing was opened").into());
    }
    let description = Map::from_iter([("network_slot".to_owned(), Value::from(apply.edit.slot.0))]);
    let plan = PagePlan::pages(
        PlanKind::Wifi,
        snapshot.identity(),
        &prepared.pages,
        description,
    );
    page_apply::run_usb(
        endpoint,
        baud,
        &plan,
        apply.output.as_deref(),
        &apply.edit.source.backup,
    )
    .await
}

#[cfg(test)]
mod tests;
