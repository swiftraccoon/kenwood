#![doc = include_str!("../README.md")]

pub use client::{
    AprsIsClient, CONNECT_TIMEOUT, KEEPALIVE_INTERVAL, MAX_IS_READ_LINE_BYTES, SEND_TIMEOUT,
};
pub use error::{AprsIsError, LoginField, LoginFieldError};
pub use events::{AprsIsEvent, AprsIsPacket, LoginRejection, LoginState};
pub use filter::{
    AprsIsFilter, FilterArea, FilterDistance, FilterError, FilterExtension, FilterOverlays,
    FilterPatterns, FilterQConstructs, FilterSymbols, FilterTypes,
};
pub use line::{
    AprsIsAddressField, AprsIsIdentity, AprsIsLine, AprsIsLineError, AprsIsPathElement,
    AprsIsRouteEntry, is_internet_marker,
};
pub use login::{AprsIsConfig, Passcode, PasscodeNumber, aprs_is_passcode, build_login_string};
pub use q_construct::{IGateError, IGateFormatError, IGateMessaging, QConstruct};
pub use uplink::{AprsIsUplinkLine, AprsIsUplinkLineError, MAX_IS_LINE_BYTES};

mod client;
mod error;
mod events;
mod filter;
mod line;
mod login;
mod q_construct;
mod uplink;
