//! A function that takes a `DCS` session does not take one of `DPlus`.

use dstar_gateway_core::session::client::{Configured, DPlus, Dcs, Session};
use dstar_gateway_core::types::Module;

fn accepts_dcs_only(_session: Session<Dcs, Configured>) {}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let session: Session<DPlus, Configured> = Session::<DPlus, _>::builder()
        .callsign("W1AW".parse()?)
        .local_module(Module::B)
        .reflector_module(Module::C)
        .peer("127.0.0.1:20001".parse()?)
        .build();
    accepts_dcs_only(session);
    Ok(())
}
