//! A `DPlus` session has no method `connect` before `authenticate`.

use dstar_gateway_core::session::client::{DPlus, Session};
use dstar_gateway_core::types::Module;
use std::time::Instant;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let session = Session::<DPlus, _>::builder()
        .callsign("W1AW".parse()?)
        .local_module(Module::B)
        .reflector_module(Module::C)
        .peer("127.0.0.1:20001".parse()?)
        .build();
    let _connecting = session.connect(Instant::now());
    Ok(())
}
