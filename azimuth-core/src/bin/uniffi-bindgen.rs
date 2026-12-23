//! Writes the Swift code of this crate, with the `UniFFI` version that the
//! crate itself uses. The build script of the app runs it.

use aprs as _;
use async_trait as _;
use ax25_codec as _;
use azimuth_core as _;
use checked_newtype as _;
use if_dsp as _;
use kenwood_schema as _;
use kenwood_thd75 as _;
use kenwood_transport as _;
use kiss_link as _;
use nmea_codec as _;
use thiserror as _;
use tokio as _;

fn main() {
    uniffi::uniffi_bindgen_main();
}
