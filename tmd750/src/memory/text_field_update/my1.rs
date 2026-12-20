//! The first own callsign for DV Gateway in PM Off: eight bytes, filled up with
//! zeros.

use checked_newtype::checked_string_traits;

use super::{
    GuardKind, GuardPolicy, PmOffGatewayGuards as Guards, TextField, TextFieldUpdate,
    TextFieldUpdateError, TextValue, check_identity, complete_page, replace_field, sealed,
};
use crate::memory::{FieldDescriptor, MenuField, menu_field};
use crate::protocol::mcp::regions::writable_page_for;
use crate::radio::Identity;
use crate::types::{DvGatewayMode, PAGE_SIZE, PROFILE_STRIDE, Page, Profile};
use kenwood_schema::{CodecSpec, FieldCodec, FieldValue, StringEncoding};

#[cfg(test)]
#[path = "my1_tests.rs"]
mod tests;

pub(super) const FIELD_NAME: &str = "dv.MyCallsignDvGatewayList[0].MyCallsignDvGateway";
const FIELD_LENGTH: usize = 8;
const FIELD_OFFSET: usize = 8;
const TARGET_ADDRESS: u32 = 331_776;
const CONTROL_ADDRESS: u32 = 323_584;
const RULE: &str = "1 to 8 uppercase ASCII letters, digits, or spaces, including a letter or digit";

/// An own callsign for DV Gateway: one to eight capital letters, digits and
/// spaces, at least one of them no space. The spaces are kept.
///
/// Whether a station has such a callsign is not checked.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct My1Callsign(String);

impl My1Callsign {
    /// The callsign with this text.
    ///
    /// # Errors
    ///
    /// Returns [`TextFieldUpdateError::InvalidText`] for a text that is empty,
    /// too long or only of spaces, and for any other character: also a small
    /// letter and `/`.
    pub fn new(value: &str) -> Result<Self, TextFieldUpdateError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(text: &str) -> Result<(), TextFieldUpdateError> {
        if text.is_empty()
            || text.len() > FIELD_LENGTH
            || !text
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b' ')
            || !text.bytes().any(|byte| byte.is_ascii_alphanumeric())
        {
            return Err(TextFieldUpdateError::InvalidText {
                field: "MY1 callsign",
                rule: RULE,
            });
        }
        Ok(())
    }

    /// The text, with its spaces.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

checked_string_traits!(My1Callsign, TextFieldUpdateError);

impl sealed::Sealed for My1Callsign {}

impl TextValue for My1Callsign {
    fn as_str(&self) -> &str {
        &self.0
    }
}

/// The page that says which profile is in use. It must stay as it was while the
/// callsign is changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlPage {
    spec: Page,
    bytes: [u8; PAGE_SIZE],
}

impl ControlPage {
    /// Where the page is.
    #[must_use]
    pub const fn spec(&self) -> Page {
        self.spec
    }

    /// Its bytes when the update was prepared.
    #[must_use]
    pub const fn bytes(&self) -> &[u8; PAGE_SIZE] {
        &self.bytes
    }
}

/// The [`GuardPolicy`] for the callsign of DV Gateway: PM Off is in use, and DV
/// Gateway is off, before each session and after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PmOffGatewayGuards;

/// What [`PmOffGatewayGuards`] needs from a session.
#[derive(Debug, Clone, Copy)]
pub struct PmOffGatewayFresh<'a> {
    /// The mode of DV Gateway that the radio reported before programming mode.
    /// It has to be off.
    pub gateway_mode: DvGatewayMode,
    /// The [`ControlPage`] as it was read in the session.
    pub control_page: &'a [u8],
}

/// What [`PmOffGatewayGuards`] needs from the connection after a session.
#[derive(Debug, Clone, Copy)]
pub struct PmOffGatewayFinal<'a> {
    /// What the radio said it is.
    pub identity: &'a Identity,
    /// The mode of DV Gateway that it reported. It has to be off.
    pub gateway_mode: DvGatewayMode,
}

impl sealed::Sealed for PmOffGatewayGuards {}

impl GuardPolicy for PmOffGatewayGuards {
    type Fresh<'a> = PmOffGatewayFresh<'a>;
    type Final<'a> = PmOffGatewayFinal<'a>;
    type Stored = ControlPage;
    const KIND: GuardKind = GuardKind::PmOffGateway;

    fn check_fresh_state(fresh: &Self::Fresh<'_>) -> Result<(), TextFieldUpdateError> {
        gateway_off(fresh.gateway_mode)
    }

    fn check_fresh_pages(
        stored: &Self::Stored,
        fresh: &Self::Fresh<'_>,
    ) -> Result<(), TextFieldUpdateError> {
        if fresh.control_page.len() != PAGE_SIZE {
            return Err(TextFieldUpdateError::ControlPageLength {
                actual: fresh.control_page.len(),
            });
        }
        if fresh.control_page != stored.bytes {
            return Err(TextFieldUpdateError::ControlPageMismatch);
        }
        Ok(())
    }

    fn check_final(
        identity: &Identity,
        facts: &Self::Final<'_>,
    ) -> Result<(), TextFieldUpdateError> {
        if facts.identity != identity {
            return Err(TextFieldUpdateError::IdentityMismatch);
        }
        gateway_off(facts.gateway_mode)
    }
}

fn gateway_off(gateway: DvGatewayMode) -> Result<(), TextFieldUpdateError> {
    if gateway == DvGatewayMode::Off {
        Ok(())
    } else {
        Err(TextFieldUpdateError::GatewayMode { actual: gateway })
    }
}

impl TextFieldUpdate<My1Callsign, Guards> {
    /// The page that holds the callsign.
    ///
    /// # Errors
    ///
    /// Returns [`TextFieldUpdateError::UnsupportedDescriptor`] if the registry
    /// does not have the settings where they are expected.
    pub fn required_page() -> Result<Page, TextFieldUpdateError> {
        Descriptors::load()?.pages().map(|(target, _)| target)
    }

    /// The page that says which profile is in use, the [`ControlPage`].
    ///
    /// # Errors
    ///
    /// Returns [`TextFieldUpdateError::UnsupportedDescriptor`] if the registry
    /// does not have the settings where they are expected.
    pub fn required_control_page() -> Result<Page, TextFieldUpdateError> {
        Descriptors::load()?.pages().map(|(_, control)| control)
    }

    /// Plan to replace the callsign `expected_current` by `desired`.
    ///
    /// `target_page` holds the bytes of [`Self::required_page`], and
    /// `control_page` those of [`Self::required_control_page`]. `None` stands
    /// for no callsign, eight zeros in the memory: as `desired` it clears the
    /// callsign.
    ///
    /// # Errors
    ///
    /// Returns an error if the radio is none that this crate writes to, a page
    /// has not 256 bytes, a profile other than PM Off is in use, DV Gateway is
    /// on, another own callsign is selected, the page holds another callsign
    /// than the expected one, or nothing would change.
    pub fn prepare(
        identity: &Identity,
        target_page: &[u8],
        control_page: &[u8],
        expected_current: Option<&My1Callsign>,
        desired: Option<&My1Callsign>,
    ) -> Result<Self, TextFieldUpdateError> {
        Self::prepare_with_fields(
            identity,
            target_page,
            control_page,
            expected_current,
            desired,
            &Descriptors::load()?,
        )
    }

    fn prepare_with_fields(
        identity: &Identity,
        target_page: &[u8],
        control_page: &[u8],
        expected_current: Option<&My1Callsign>,
        requested: Option<&My1Callsign>,
        fields: &Descriptors<'_>,
    ) -> Result<Self, TextFieldUpdateError> {
        check_identity(identity)?;
        let (page, control_spec) = fields.pages()?;
        let original = complete_page(target_page)?;
        let control: [u8; PAGE_SIZE] =
            control_page
                .try_into()
                .map_err(|_| TextFieldUpdateError::ControlPageLength {
                    actual: control_page.len(),
                })?;
        validate_stored_guards(&original, &control)?;
        let desired = replace_field(
            &original,
            (FIELD_OFFSET..FIELD_OFFSET + FIELD_LENGTH).into(),
            &encode_field(fields.callsign, expected_current)?,
            &encode_field(fields.callsign, requested)?,
            expected_current == requested,
        )?;
        Ok(Self::new(
            TextField::PmOffMy1Callsign,
            identity.clone(),
            page,
            original,
            desired,
            expected_current.cloned(),
            requested.cloned(),
            ControlPage {
                spec: control_spec,
                bytes: control,
            },
        ))
    }

    /// Where the [`ControlPage`] is.
    #[must_use]
    pub const fn control_page_spec(&self) -> Page {
        self.guards.spec
    }

    /// The bytes that the [`ControlPage`] must have in both sessions.
    #[must_use]
    pub const fn control_page(&self) -> &[u8; PAGE_SIZE] {
        &self.guards.bytes
    }
}

/// A setting as the update expects it in the registry, and its page.
#[derive(Clone, Copy)]
struct FieldPin {
    descriptor: FieldDescriptor,
    menu: &'static str,
    options: Option<usize>,
    page_address: u32,
}

const CALLSIGN: FieldPin = FieldPin {
    descriptor: FieldDescriptor::per_profile(
        FIELD_NAME,
        331_784,
        PROFILE_STRIDE,
        FieldCodec::constant(CodecSpec::FixedString {
            len: FIELD_LENGTH,
            encoding: StringEncoding::Utf8,
            padding: 0,
        }),
    ),
    menu: "dv",
    options: None,
    page_address: TARGET_ADDRESS,
};
const GATEWAY: FieldPin = FieldPin {
    descriptor: FieldDescriptor::per_profile(
        "dv.DvGatewayModeDvGateway",
        TARGET_ADDRESS,
        PROFILE_STRIDE,
        FieldCodec::constant(CodecSpec::Byte { min: 0, max: 2 }),
    ),
    menu: "dv",
    options: Some(3),
    page_address: TARGET_ADDRESS,
};
const MY_SELECTION: FieldPin = FieldPin {
    descriptor: FieldDescriptor::per_profile(
        "dv.MyCallsignSelectDvGateway",
        331_777,
        PROFILE_STRIDE,
        FieldCodec::constant(CodecSpec::Byte { min: 0, max: 255 }),
    ),
    menu: "dv",
    options: None,
    page_address: TARGET_ADDRESS,
};
const PM_SELECTION: FieldPin = FieldPin {
    descriptor: FieldDescriptor::new(
        "pm.PmSelect",
        323_593,
        FieldCodec::constant(CodecSpec::Byte { min: 0, max: 6 }),
    ),
    menu: "pm",
    options: Some(7),
    page_address: CONTROL_ADDRESS,
};

/// The settings that the update reads.
struct Descriptors<'a> {
    callsign: &'a MenuField,
    gateway: &'a MenuField,
    my_selection: &'a MenuField,
    pm_selection: &'a MenuField,
}

impl Descriptors<'static> {
    fn load() -> Result<Self, TextFieldUpdateError> {
        let resolve = |pin: FieldPin| {
            menu_field(pin.descriptor.name).ok_or(TextFieldUpdateError::UnsupportedDescriptor)
        };
        Ok(Self {
            callsign: resolve(CALLSIGN)?,
            gateway: resolve(GATEWAY)?,
            my_selection: resolve(MY_SELECTION)?,
            pm_selection: resolve(PM_SELECTION)?,
        })
    }
}

impl Descriptors<'_> {
    fn pages(&self) -> Result<(Page, Page), TextFieldUpdateError> {
        let target = supported_page(self.callsign, CALLSIGN)?;
        if supported_page(self.gateway, GATEWAY)? != target
            || supported_page(self.my_selection, MY_SELECTION)? != target
        {
            return Err(TextFieldUpdateError::UnsupportedDescriptor);
        }
        Ok((target, supported_page(self.pm_selection, PM_SELECTION)?))
    }
}

fn supported_page(field: &MenuField, pin: FieldPin) -> Result<Page, TextFieldUpdateError> {
    let options_match = pin.options.map_or_else(
        || field.enum_type.is_none() && field.options.is_empty(),
        |count| {
            field.enum_type.is_some()
                && field.options.len() == count
                && field
                    .options
                    .iter()
                    .enumerate()
                    .all(|(index, option)| usize::try_from(option.raw).ok() == Some(index))
        },
    );
    if field.descriptor != pin.descriptor
        || field.menu != pin.menu
        || !options_match
        || !field.allowed_values.is_empty()
        || field.storage_transform.is_some()
        || field.is_blob
    {
        return Err(TextFieldUpdateError::UnsupportedDescriptor);
    }
    let address = field
        .descriptor
        .address(Some(Profile::PmOff))
        .map_err(|_| TextFieldUpdateError::UnsupportedDescriptor)?;
    let page = writable_page_for(address)
        .filter(|page| page.address().as_u32() == pin.page_address && page.len() == PAGE_SIZE)
        .ok_or(TextFieldUpdateError::UnsupportedDescriptor)?;
    let length = u32::try_from(field.descriptor.codec.encoded_len())
        .map_err(|_| TextFieldUpdateError::UnsupportedDescriptor)?;
    if address
        .as_u32()
        .checked_add(length)
        .is_none_or(|end| end > page.end())
    {
        return Err(TextFieldUpdateError::UnsupportedDescriptor);
    }
    Ok(page)
}

fn validate_stored_guards(
    target: &[u8; PAGE_SIZE],
    control: &[u8; PAGE_SIZE],
) -> Result<(), TextFieldUpdateError> {
    let pm = *control
        .get(9)
        .ok_or(TextFieldUpdateError::UnsupportedDescriptor)?;
    if pm != 0 {
        return Err(TextFieldUpdateError::PmSelection { actual: pm });
    }
    let gateway = DvGatewayMode::from(
        *target
            .first()
            .ok_or(TextFieldUpdateError::UnsupportedDescriptor)?,
    );
    gateway_off(gateway)?;
    let selection = *target
        .get(1)
        .ok_or(TextFieldUpdateError::UnsupportedDescriptor)?;
    if selection != 0 {
        return Err(TextFieldUpdateError::MySelection { actual: selection });
    }
    Ok(())
}

/// The stored form of a callsign, or of none.
fn encode_field(
    field: &MenuField,
    callsign: Option<&My1Callsign>,
) -> Result<[u8; FIELD_LENGTH], TextFieldUpdateError> {
    callsign.map_or(Ok([0; FIELD_LENGTH]), |value| encode_callsign(field, value))
}

fn encode_callsign(
    field: &MenuField,
    callsign: &My1Callsign,
) -> Result<[u8; FIELD_LENGTH], TextFieldUpdateError> {
    let encoded = field
        .descriptor
        .encode(FieldValue::Text(callsign.as_str()))
        .map_err(|_| TextFieldUpdateError::UnsupportedDescriptor)?;
    if encoded.len() != FIELD_LENGTH {
        return Err(TextFieldUpdateError::UnsupportedDescriptor);
    }
    let mut bytes = [0; FIELD_LENGTH];
    bytes
        .get_mut(..callsign.as_str().len())
        .ok_or(TextFieldUpdateError::UnsupportedDescriptor)?
        .copy_from_slice(callsign.as_str().as_bytes());
    for (index, patch) in encoded.into_iter().enumerate() {
        if index != patch.offset()
            || patch.mask() != u8::MAX
            || bytes.get(patch.offset()) != Some(&patch.value())
        {
            return Err(TextFieldUpdateError::UnsupportedDescriptor);
        }
    }
    Ok(bytes)
}
