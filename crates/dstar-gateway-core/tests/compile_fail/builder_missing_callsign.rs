//! A builder without a callsign has no method `build`.

use dstar_gateway_core::session::client::{DExtra, Session};
use dstar_gateway_core::types::Module;

fn main() {
    let builder = Session::<DExtra, _>::builder()
        .local_module(Module::B)
        .reflector_module(Module::C)
        .peer("127.0.0.1:30001".parse().unwrap());
    let _session = builder.build();
}
