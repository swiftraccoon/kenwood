//! A builder without the module of the station has no method `build`.

use dstar_gateway_core::session::client::{DExtra, Session};
use dstar_gateway_core::types::Module;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let builder = Session::<DExtra, _>::builder()
        .callsign("W1AW".parse()?)
        .reflector_module(Module::C)
        .peer("127.0.0.1:30001".parse()?);
    let _session = builder.build();
    Ok(())
}
