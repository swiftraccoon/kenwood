//! The Lodestar app uses Bluetooth on macOS only in its helper process.

use {
    aprs as _, checked_newtype as _, dstar_gateway as _, dstar_gateway_core as _,
    kenwood_thd75 as _, lodestar_core as _, mbelib_rs as _, mmdvm_core as _, nmea_codec as _,
    thiserror as _, tokio as _, tracing as _, tracing_subscriber as _, uniffi as _,
};

#[test]
fn the_app_leaves_bluetooth_to_its_helper() {
    let app = include_str!("../../../apps/lodestar/Shared/Transport/IOBluetoothTransport.swift");
    for own in [
        "import IOBluetooth",
        "IOBluetoothRFCOMMChannel",
        "closeConnection()",
    ] {
        assert!(!app.contains(own), "the app has {own}");
    }
    for helper in [
        "lodestar_bt_helper_spawn",
        "lodestar_bt_helper_terminate",
        "BluetoothHelperPipeReader",
    ] {
        assert!(app.contains(helper), "the app does not use {helper}");
    }
}

#[test]
fn the_helper_is_the_one_of_kenwood_transport() {
    let helper = include_str!("../../../apps/lodestar/Shared/Transport/IOBluetoothHelper.m");
    for part in [
        "#include \"../../../../crates/kenwood-transport/src/bluetooth_mac.m\"",
        "F_DUPFD_CLOEXEC",
        "child_liveness_text",
        "posix_spawn(",
        "waitpid(",
    ] {
        assert!(helper.contains(part), "the helper lacks {part}");
    }
    assert!(
        !helper.contains("closeConnection"),
        "closing the channel leaves other connections to the radio alone"
    );
}
