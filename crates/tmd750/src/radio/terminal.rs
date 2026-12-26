//! Reflector Terminal: the radio as a D-STAR modem for a program on the
//! computer.
//!
//! In Terminal Mode (Menu 650) the radio exchanges its D-STAR voice and data
//! with a program on the computer instead of sending them over the air. It
//! speaks the protocol of an MMDVM modem on the port that Menu 986 names, and
//! takes no commands there meanwhile. Menu 670 says whether the program works
//! with reflectors or with a repeater; this module sets it to reflectors.
//!
//! No command switches this on. It is written into the memory in programming
//! mode, so the radio starts again each time. A program needs two ports for it:
//! one that becomes the modem, and another one for commands, to leave the mode
//! again.
//!
//! | To | Use |
//! |---|---|
//! | enter the mode over USB, and get the modem at the other USB port | [`UsbRadio::start_terminal`](crate::UsbRadio::start_terminal) |
//! | enter the mode, get the modem and put the old settings back later | [`TerminalLifecycle`](lifecycle::TerminalLifecycle) |
//! | work out which pages change | [`TerminalPlan`] |
//! | write a plan in one programming session | [`program_terminal`](session::program_terminal) |
//! | wait until the radio answers as a modem | [`acquire_modem`](transition::acquire_modem) |
//!
//! This was tried on a radio with firmware 1.02 in PM Off, with Bluetooth as
//! the modem and the panel's USB port for commands.

use super::Identity;
use super::menu::ScopedMenuField;
use super::programming::PageReplacement;
use crate::error::{Error, SchemaError};
use crate::memory::{
    Configuration, ConfigurationError, MenuField, PatchPlanner, TerminalGatewayRoute, menu_field,
};
use crate::protocol::mcp::{PagePatch, regions};
use crate::types::{DvGatewayMode, Page, Profile, Region};
use kenwood_schema::{CodecSpec, DecodedFieldValue, FieldValue, StringEncoding};

pub mod lifecycle;
pub mod session;
#[cfg(test)]
mod tests;
pub mod transition;

const PM_FIELD: &str = "pm.PmSelect";
const USB_FIELD: &str = "radio.UsbFunction";
const ROUTE_FIELD: &str = "radio.DvGatewayInterface";
const GATEWAY_FIELD: &str = "dv.DvGatewayModeDvGateway";
const SUBTYPE_FIELD: &str = "dv.SelectTerminalMode";
const GATEWAY_CALLSIGN_FIELD: &str = "dv.GatewayCallsign";
const GATEWAY_REPEATER_SERVER_FIELD: &str = "dv.GatewayRepeaterServer";
const GATEWAY_CALLSIGN_LEN: usize = 8;
const GATEWAY_REPEATER_SERVER_LEN: usize = 64;
const FORMAT: &str = "memory format";
/// The byte that says how the settings are stored.
const FORMAT_BYTE: Region = Region::const_new(10, 11);
/// The page of [`FORMAT_BYTE`].
const FORMAT_PAGE: Region = Region::const_new(8, 48);

/// What a [`TerminalPlan`] sets DV Gateway Mode (Menu 650) to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalTarget {
    /// Off. Menu 670 (reflector or repeater) stays as it is.
    Off,
    /// Terminal Mode, and Menu 670 to reflector.
    ReflectorTerminal,
}

impl TerminalTarget {
    const fn gateway(self) -> DvGatewayMode {
        match self {
            Self::Off => DvGatewayMode::Off,
            Self::ReflectorTerminal => DvGatewayMode::Terminal,
        }
    }
}

/// The gateway callsign (Menu 660) and the gateway repeater server (Menu 661)
/// for [`TerminalPlan::with_gateway`].
///
/// They are stored as they are given, without padding or change of case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalGatewayIdentity {
    callsign: String,
    repeater_server: String,
}

impl TerminalGatewayIdentity {
    /// Check both texts.
    ///
    /// The callsign has 1 to 8 capital letters, digits and spaces, and the server 1
    /// to 64 printable ASCII characters. Neither may consist of spaces alone.
    ///
    /// # Errors
    ///
    /// Returns [`TerminalPlanError::InvalidGatewayCallsign`] or
    /// [`TerminalPlanError::InvalidGatewayRepeaterServer`].
    pub fn new(callsign: &str, repeater_server: &str) -> Result<Self, TerminalPlanError> {
        let callsign_field = gateway_field(GATEWAY_CALLSIGN_FIELD, GATEWAY_CALLSIGN_LEN)?;
        if callsign.is_empty()
            || callsign.len() > GATEWAY_CALLSIGN_LEN
            || !callsign
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b' ')
            || !callsign.bytes().any(|byte| byte.is_ascii_alphanumeric())
        {
            return Err(TerminalPlanError::InvalidGatewayCallsign {
                field: GATEWAY_CALLSIGN_FIELD,
            });
        }
        let _encoded = callsign_field
            .descriptor
            .encode(FieldValue::Text(callsign))
            .map_err(|_| TerminalPlanError::InvalidGatewayCallsign {
                field: GATEWAY_CALLSIGN_FIELD,
            })?;
        let server_field =
            gateway_field(GATEWAY_REPEATER_SERVER_FIELD, GATEWAY_REPEATER_SERVER_LEN)?;
        if repeater_server.is_empty()
            || repeater_server.len() > GATEWAY_REPEATER_SERVER_LEN
            || !repeater_server
                .bytes()
                .all(|byte| byte.is_ascii_graphic() || byte == b' ')
            || !repeater_server.bytes().any(|byte| byte != b' ')
        {
            return Err(TerminalPlanError::InvalidGatewayRepeaterServer {
                field: GATEWAY_REPEATER_SERVER_FIELD,
            });
        }
        let _encoded = server_field
            .descriptor
            .encode(FieldValue::Text(repeater_server))
            .map_err(|_| TerminalPlanError::InvalidGatewayRepeaterServer {
                field: GATEWAY_REPEATER_SERVER_FIELD,
            })?;
        Ok(Self {
            callsign: callsign.to_owned(),
            repeater_server: repeater_server.to_owned(),
        })
    }

    /// The gateway callsign.
    #[must_use]
    pub fn callsign(&self) -> &str {
        &self.callsign
    }

    /// The host name or address of the gateway repeater.
    #[must_use]
    pub fn repeater_server(&self) -> &str {
        &self.repeater_server
    }
}

/// The pages that change to enter Reflector Terminal or to leave it.
///
/// A plan is made from pages that were read from the radio, and works on the PM
/// profile that was in use then:
///
/// ```
/// use kenwood_tmd750::memory::Configuration;
/// use kenwood_tmd750::{TerminalGatewayRoute, TerminalPlan, TerminalPlanError};
///
/// fn there_and_back(
///     memory: &Configuration,
/// ) -> Result<(TerminalPlan, TerminalPlan), TerminalPlanError> {
///     let enter = TerminalPlan::for_route(memory, TerminalGatewayRoute::Bluetooth)?;
///     let leave = enter.restoration()?;
///     Ok((enter, leave))
/// }
/// ```
///
/// It changes DV Gateway Mode (Menu 650) and reflector or repeater (Menu 670),
/// and on request the port of the modem (Menu 986), the gateway callsign
/// (Menu 660) and the gateway repeater server (Menu 661). Everything else stays
/// as it is.
///
/// [`McpSession::compare_exchange_terminal`](super::programming::McpSession::compare_exchange_terminal)
/// writes it, if all of its pages still are as they were.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalPlan {
    identity: Identity,
    profile: Profile,
    route: TerminalGatewayRoute,
    target_route: TerminalGatewayRoute,
    before: DvGatewayMode,
    target: TerminalTarget,
    replacements: Vec<PageReplacement>,
}

impl TerminalPlan {
    /// Plan `target` from what was read of a radio's memory. The port of the modem
    /// stays as it is.
    ///
    /// When the radio is set like this already, the plan compares its pages and
    /// writes nothing.
    ///
    /// # Errors
    ///
    /// - [`TerminalPlanError::UnsupportedIdentity`]: the radio is not one of
    ///   [`WRITE_TARGETS`](super::WRITE_TARGETS).
    /// - [`TerminalPlanError::MemoryFormat`]: the memory has a format that this
    ///   crate does not know.
    /// - [`TerminalPlanError::GuardValue`]: Menu 980 (USB Function) is not COM+AF
    ///   In/Out, DV Gateway Mode is Direct Mode, Terminal Mode is on for a
    ///   repeater, or one of these settings has a value that this crate does not
    ///   know.
    /// - [`TerminalPlanError::Schema`] or [`TerminalPlanError::Configuration`]:
    ///   `memory` lacks one of the [required pages](Self::required_pages).
    pub fn new(memory: &Configuration, target: TerminalTarget) -> Result<Self, TerminalPlanError> {
        Self::prepare(memory, target, RouteRequest::Preserve, None)
    }

    fn prepare(
        memory: &Configuration,
        target: TerminalTarget,
        route: RouteRequest,
        gateway: Option<&TerminalGatewayIdentity>,
    ) -> Result<Self, TerminalPlanError> {
        let identity = memory.identity();
        if !identity.is_write_target() {
            return Err(TerminalPlanError::UnsupportedIdentity {
                actual: identity.clone(),
            });
        }
        let guards = Guards::read(memory)?;
        let mut planner = PatchPlanner::new();
        let _gateway = planner.set_menu(
            guards.gateway.field(),
            guards.gateway.profile(),
            FieldValue::Unsigned(u64::from(u8::from(target.gateway()))),
        )?;
        if target == TerminalTarget::ReflectorTerminal {
            let _subtype = planner.set_menu(
                guards.subtype.field(),
                guards.subtype.profile(),
                FieldValue::Unsigned(0),
            )?;
        }
        if let Some(gateway) = gateway {
            let callsign = selection(GATEWAY_CALLSIGN_FIELD, Some(guards.profile))?;
            let _callsign = planner.set_menu(
                callsign.field(),
                callsign.profile(),
                FieldValue::Text(gateway.callsign()),
            )?;
            let server = selection(GATEWAY_REPEATER_SERVER_FIELD, Some(guards.profile))?;
            let _server = planner.set_menu(
                server.field(),
                server.profile(),
                FieldValue::Text(gateway.repeater_server()),
            )?;
        }
        let target_route = match route {
            RouteRequest::Preserve => guards.route,
            RouteRequest::Select(route) => {
                let field = selection(ROUTE_FIELD, Some(guards.profile))?;
                let _route = planner.set_menu(
                    field.field(),
                    field.profile(),
                    FieldValue::Unsigned(route_value(route)),
                )?;
                route
            }
        };
        let patches = planner.finish()?;
        let mut changed = memory.clone();
        patches
            .apply(&mut changed)
            .map_err(ConfigurationError::from)?;
        let mut relied_on = guards.pages;
        relied_on.extend(patches.pages().iter().map(PagePatch::page));
        Ok(Self {
            identity: identity.clone(),
            profile: guards.profile,
            route: guards.route,
            target_route,
            before: guards.before,
            target,
            replacements: memory.guarded_replacements(&changed, relied_on)?,
        })
    }

    /// Plan Reflector Terminal with the modem on the port `route`.
    ///
    /// The radio then takes no more commands on that port. To leave the mode again
    /// the program needs another port, and the plan that [`Self::restoration`]
    /// makes.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::new`].
    pub fn for_route(
        memory: &Configuration,
        route: TerminalGatewayRoute,
    ) -> Result<Self, TerminalPlanError> {
        Self::prepare(
            memory,
            TerminalTarget::ReflectorTerminal,
            RouteRequest::Select(route),
            None,
        )
    }

    /// Plan Reflector Terminal with the modem on the port `route`, a new gateway
    /// callsign and a new gateway repeater server.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::new`].
    pub fn with_gateway(
        memory: &Configuration,
        route: TerminalGatewayRoute,
        gateway: &TerminalGatewayIdentity,
    ) -> Result<Self, TerminalPlanError> {
        Self::prepare(
            memory,
            TerminalTarget::ReflectorTerminal,
            RouteRequest::Select(route),
            Some(gateway),
        )
    }

    /// The pages that a plan can need, in the order of their addresses.
    ///
    /// They cover all six PM profiles, because the profile in use is known only
    /// after they are read. They are no full backup.
    ///
    /// # Errors
    ///
    /// Returns an error when this crate's own table of settings lacks one of them.
    pub fn required_pages() -> Result<Vec<Page>, TerminalPlanError> {
        let mut needed = vec![FORMAT_BYTE, selection(PM_FIELD, None)?.region()];
        for profile in Profile::ALL {
            for name in [
                USB_FIELD,
                ROUTE_FIELD,
                GATEWAY_FIELD,
                SUBTYPE_FIELD,
                GATEWAY_CALLSIGN_FIELD,
                GATEWAY_REPEATER_SERVER_FIELD,
            ] {
                needed.push(selection(name, Some(profile))?.region());
            }
        }
        Ok(regions::pages_holding(&needed))
    }

    /// The radio that the plan was made for.
    #[must_use]
    pub const fn identity(&self) -> &Identity {
        &self.identity
    }

    /// The PM profile that was in use, which the plan changes.
    #[must_use]
    pub const fn profile(&self) -> Profile {
        self.profile
    }

    /// The port of the modem before the plan is written.
    #[must_use]
    pub const fn route(&self) -> TerminalGatewayRoute {
        self.route
    }

    /// The port of the modem after the plan is written.
    #[must_use]
    pub const fn target_route(&self) -> TerminalGatewayRoute {
        self.target_route
    }

    /// DV Gateway Mode before the plan is written.
    #[must_use]
    pub const fn before(&self) -> DvGatewayMode {
        self.before
    }

    /// What DV Gateway Mode is set to.
    #[must_use]
    pub const fn target(&self) -> TerminalTarget {
        self.target
    }

    /// The pages of the plan in order of their address, with those that are only
    /// compared.
    #[must_use]
    pub fn replacements(&self) -> &[PageReplacement] {
        &self.replacements
    }

    /// The plan that puts back every byte that this one changes.
    ///
    /// It expects the pages to be as this plan leaves them. If the radio holds
    /// something else, because this plan was not written or only in part, writing
    /// it changes nothing.
    ///
    /// It also puts back the port of the modem and Menu 670, which
    /// [`TerminalTarget::Off`] leaves as they are.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::new`].
    pub fn restoration(&self) -> Result<Self, TerminalPlanError> {
        let expected = Configuration::from_pages(
            self.identity.clone(),
            self.replacements
                .iter()
                .map(|replacement| (replacement.page(), replacement.replacement().to_vec())),
        )?;
        let target = match self.before {
            DvGatewayMode::Off => TerminalTarget::Off,
            DvGatewayMode::Terminal => TerminalTarget::ReflectorTerminal,
            other @ (DvGatewayMode::Direct | DvGatewayMode::Unnamed(_)) => {
                return Err(TerminalPlanError::GuardValue {
                    field: GATEWAY_FIELD,
                    actual: u64::from(u8::from(other)),
                });
            }
        };
        let mut reverse = Self::new(&expected, target)?;
        reverse.target_route = self.route;
        reverse.replacements = self
            .replacements
            .iter()
            .map(|replacement| {
                PageReplacement::new(
                    replacement.page(),
                    replacement.replacement(),
                    replacement.expected(),
                )
            })
            .collect::<Result<_, _>>()
            .map_err(Error::from)?;
        Ok(reverse)
    }

    /// Check that `actual` is the radio that the plan was made for.
    pub(crate) fn validate_identity(&self, actual: &Identity) -> Result<(), TerminalPlanError> {
        if actual == &self.identity {
            Ok(())
        } else {
            Err(TerminalPlanError::IdentityMismatch {
                expected: self.identity.clone(),
                actual: actual.clone(),
            })
        }
    }
}

/// Whether the port of the modem stays as it is.
#[derive(Clone, Copy)]
enum RouteRequest {
    Preserve,
    Select(TerminalGatewayRoute),
}

const fn route_value(route: TerminalGatewayRoute) -> u64 {
    match route {
        TerminalGatewayRoute::MainUnit => 0,
        TerminalGatewayRoute::ControlPanel => 1,
        TerminalGatewayRoute::Bluetooth => 2,
    }
}

/// The settings that a plan depends on, and the pages that hold them.
struct Guards {
    profile: Profile,
    route: TerminalGatewayRoute,
    before: DvGatewayMode,
    gateway: ScopedMenuField<'static>,
    subtype: ScopedMenuField<'static>,
    pages: Vec<Page>,
}

impl Guards {
    fn read(memory: &Configuration) -> Result<Self, TerminalPlanError> {
        // The format of the memory is no setting. Its page is compared as well.
        let format = memory.array(FORMAT_BYTE);
        let [format] = format.map_err(|source| SchemaError::NotRead {
            field: FORMAT,
            source,
        })?;
        if format != 0 {
            return Err(TerminalPlanError::MemoryFormat { actual: format });
        }
        let pm = selection(PM_FIELD, None)?;
        let raw = unsigned(memory, pm)?;
        let profile = u8::try_from(raw)
            .ok()
            .and_then(|value| Profile::try_from(value).ok())
            .ok_or(TerminalPlanError::GuardValue {
                field: PM_FIELD,
                actual: raw,
            })?;
        let usb = selection(USB_FIELD, Some(profile))?;
        let _usb = require_value(memory, usb, &[0])?;
        let route_selection = selection(ROUTE_FIELD, Some(profile))?;
        let route = match require_value(memory, route_selection, &[0, 1, 2])? {
            0 => TerminalGatewayRoute::MainUnit,
            1 => TerminalGatewayRoute::ControlPanel,
            _ => TerminalGatewayRoute::Bluetooth,
        };
        let gateway = selection(GATEWAY_FIELD, Some(profile))?;
        let before = match require_value(memory, gateway, &[0, 2])? {
            0 => DvGatewayMode::Off,
            _ => DvGatewayMode::Terminal,
        };
        let subtype = selection(SUBTYPE_FIELD, Some(profile))?;
        let allowed_subtypes: &[u64] = if before == DvGatewayMode::Terminal {
            &[0]
        } else {
            &[0, 1]
        };
        let _subtype = require_value(memory, subtype, allowed_subtypes)?;
        let mut pages = FORMAT_PAGE.pages();
        for field in [pm, usb, route_selection, gateway, subtype] {
            pages.extend(field.pages());
        }
        Ok(Self {
            profile,
            route,
            before,
            gateway,
            subtype,
            pages,
        })
    }
}

fn gateway_field(name: &'static str, len: usize) -> Result<&'static MenuField, TerminalPlanError> {
    let field = menu_field(name).ok_or(TerminalPlanError::GuardDescriptor { field: name })?;
    let descriptor = &field.descriptor;
    let shape = !field.is_blob
        && descriptor.is_per_profile()
        && matches!(
            descriptor.codec.spec(),
            CodecSpec::FixedString {
                len: actual,
                encoding: StringEncoding::Utf8,
                padding: 0,
            } if actual == len
        );
    if shape {
        Ok(field)
    } else {
        Err(TerminalPlanError::GuardDescriptor { field: name })
    }
}

fn selection(
    name: &'static str,
    profile: Option<Profile>,
) -> Result<ScopedMenuField<'static>, TerminalPlanError> {
    let field = menu_field(name).ok_or(TerminalPlanError::GuardDescriptor { field: name })?;
    Ok(ScopedMenuField::new(field, profile)?)
}

fn unsigned(memory: &Configuration, field: ScopedMenuField<'_>) -> Result<u64, TerminalPlanError> {
    let descriptor = &field.field().descriptor;
    match memory.field(descriptor, field.profile())? {
        DecodedFieldValue::Unsigned(raw) => Ok(raw),
        _ => Err(TerminalPlanError::GuardDescriptor {
            field: descriptor.name,
        }),
    }
}

fn require_value(
    memory: &Configuration,
    field: ScopedMenuField<'_>,
    allowed: &[u64],
) -> Result<u64, TerminalPlanError> {
    let actual = unsigned(memory, field)?;
    if allowed.contains(&actual) {
        Ok(actual)
    } else {
        Err(TerminalPlanError::GuardValue {
            field: field.field().descriptor.name,
            actual,
        })
    }
}

/// Why a [`TerminalPlan`] could not be made or written.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TerminalPlanError {
    /// The radio is not one of [`WRITE_TARGETS`](super::WRITE_TARGETS).
    #[error("Terminal plans require TM-D750 firmware 1.02 and type K,2,1")]
    UnsupportedIdentity {
        /// The radio that the plan was asked for.
        actual: Identity,
    },
    /// The connected radio is not the one that the plan was made for.
    #[error("current Terminal session identity differs from the plan identity")]
    IdentityMismatch {
        /// The radio that the plan was made for.
        expected: Identity,
        /// The connected radio.
        actual: Identity,
    },
    /// This crate's own table of settings lacks a field, or has it in another form.
    #[error("Terminal guard {field} has an unsupported descriptor")]
    GuardDescriptor {
        /// The setting.
        field: &'static str,
    },
    /// The memory has a format that this crate does not know.
    #[error("Terminal plans require memory-format byte zero, got {actual}")]
    MemoryFormat {
        /// The byte at address 10, which is 0 in the known format.
        actual: u8,
    },
    /// A setting has a value with which no plan is made.
    #[error("Terminal lifecycle does not admit {field} value {actual}")]
    GuardValue {
        /// The setting.
        field: &'static str,
        /// Its value.
        actual: u64,
    },
    /// The gateway callsign is empty, too long, or has a character that it may not
    /// have.
    #[error(
        "Gateway callsign {field} requires 1 to 8 uppercase ASCII letters, digits, or spaces with at least one alphanumeric"
    )]
    InvalidGatewayCallsign {
        /// The setting.
        field: &'static str,
    },
    /// The gateway repeater server is empty, too long, or has a character that it
    /// may not have.
    #[error(
        "Gateway repeater server {field} requires 1 to 64 printable ASCII bytes with at least one non-space"
    )]
    InvalidGatewayRepeaterServer {
        /// The setting.
        field: &'static str,
    },
    /// A value does not fit its setting, or the setting was not read.
    #[error(transparent)]
    Schema(#[from] SchemaError),
    /// A page that changes, or that the plan depends on, was not read.
    #[error(transparent)]
    Configuration(#[from] ConfigurationError),
    /// Writing the plan failed.
    #[error(transparent)]
    Operation(#[from] Error),
}
