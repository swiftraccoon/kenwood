//! A builder for `DCS` without the name of the reflector has no method `build`.

use dstar_gateway_core::{Configured, Dcs, Module, Session};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let builder = Session::<Dcs, Configured>::builder()
        .callsign("W1AW".parse()?)
        .local_module(Module::B)
        .reflector_module(Module::C)
        .peer("127.0.0.1:30051".parse()?);
    let _session = builder.build();
    Ok(())
}
