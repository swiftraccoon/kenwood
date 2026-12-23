//! The configuration of `ircddbgateway`, the D-STAR gateway of the panel.
//!
//! [`CONFIG`] and [`DEFAULT_CONFIG`] are a [`ConfigFile`] without sections. The
//! panel changes the settings here and copies every other line; [`update`]
//! does the same.

use crate::Error;
use crate::config_file::{ConfigFile, Key};

/// The path of the configuration.
pub const CONFIG: &str = "/etc/dstar/ircddbgateway";
/// The path of the default configuration.
pub const DEFAULT_CONFIG: &str = "/etc/dsconf/ircddbgateway_def";

/// What the panel writes to [`DEFAULT_CONFIG`].
pub const DEFAULT_CONFIG_TEXT: &str = "\
gatewayType=0
gatewayCallsign=
gatewayAddress=0.0.0.0
icomAddress=172.16.0.20
icomPort=20000
hbAddress=127.0.0.1
hbPort=20010
repeaterCall1=
repeaterBand1=
repeaterType1=0
repeaterAddress1=127.0.0.1
repeaterPort1=20011
dplusEnabled=1
dplusMaxDongles=5
dplusLogin=
dcsEnabled=1
ccsEnabled=0
xlxEnabled=1
xlxHostsFileUrl=http://xlxapi.rlx.lu/api.php?do=GetXLXDMRMaster
";

/// The callsign of the gateway, which can have spaces at its end.
pub const GATEWAY_CALLSIGN: Key<str> = Key::text("", "gatewayCallsign");
/// The callsign of the repeater, which can have spaces at its end.
pub const REPEATER_CALLSIGN: Key<str> = Key::text("", "repeaterCall1");
/// The module letter of the repeater.
pub const REPEATER_MODULE: Key<str> = Key::text("", "repeaterBand1");
/// The user name for ircDDB.
pub const IRCDDB_USERNAME: Key<str> = Key::text("", "ircddbUsername");
/// The callsign for `DPlus` reflectors.
pub const DPLUS_LOGIN: Key<str> = Key::text("", "dplusLogin");
/// Whether the gateway connects to `DPlus` reflectors.
pub const DPLUS_ENABLED: Key<bool> = Key::flag("", "dplusEnabled");
/// Whether the gateway connects to ircDDB.
pub const IRCDDB_ENABLED: Key<bool> = Key::flag("", "ircddbEnabled");
/// Whether the gateway writes a log.
pub const LOG_ENABLED: Key<bool> = Key::flag("", "logEnabled");

/// Changes the settings as the panel does.
///
/// The callsign of the repeater is also the one for ircDDB and `DPlus`. `DPlus`
/// is on, ircDDB and the log are off.
///
/// ```
/// use tmd750_panel::config_file::ConfigFile;
/// use tmd750_panel::dstar_gateway::{DEFAULT_CONFIG_TEXT, DPLUS_LOGIN, update};
///
/// let mut config = ConfigFile::from(DEFAULT_CONFIG_TEXT);
/// update(&mut config, "W1AW    ", "W1AW   B", "B")?;
/// assert_eq!(config.get(&DPLUS_LOGIN)?.as_deref(), Some("W1AW   B"));
/// # Ok::<(), tmd750_panel::Error>(())
/// ```
///
/// # Errors
///
/// Returns [`Error::InvalidSecret`] and changes nothing when an argument has a
/// line break.
pub fn update(
    config: &mut ConfigFile,
    gateway_callsign: &str,
    repeater_callsign: &str,
    repeater_module: &str,
) -> Result<(), Error> {
    let mut updated = config.clone();
    updated.set(&GATEWAY_CALLSIGN, gateway_callsign)?;
    updated.set(&REPEATER_CALLSIGN, repeater_callsign)?;
    updated.set(&REPEATER_MODULE, repeater_module)?;
    updated.set(&IRCDDB_USERNAME, repeater_callsign)?;
    updated.set(&DPLUS_LOGIN, repeater_callsign)?;
    updated.set(&DPLUS_ENABLED, &true)?;
    updated.set(&IRCDDB_ENABLED, &false)?;
    updated.set(&LOG_ENABLED, &false)?;
    *config = updated;
    Ok(())
}

#[cfg(test)]
mod tests;
