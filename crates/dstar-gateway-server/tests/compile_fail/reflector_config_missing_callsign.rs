//! The settings of a reflector without a callsign. Its type is still `Missing`,
//! and the builder then has no method `build`.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use dstar_gateway_server::ReflectorConfig;

fn main() {
    let builder = ReflectorConfig::builder()
        .modules([])
        .bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0));
    let _config = builder.build();
}
