//! Verify CAT WRITE commands work by sending through the library's serialize().
//! Tests: set value → read back → verify change → restore original.
//!
//! Run: cargo test --test cat_write_verification -- --ignored --nocapture
//! --test-threads=1

use kenwood_thd75::radio::Radio;
use kenwood_thd75::transport::SerialTransport;
use kenwood_thd75::types::*;

fn connect() -> Radio<SerialTransport> {
    let ports = SerialTransport::discover_usb().unwrap();
    Radio::new(SerialTransport::open(&ports[0].port_name).unwrap())
}

macro_rules! test_write {
    ($radio:expr, $name:expr, $read:expr, $write_new:expr, $read_after:expr, $restore:expr, $check:expr) => {{
        print!("  {:<25}", $name);
        let original = $read;
        let write_result = $write_new;
        match write_result {
            Ok(_) => {
                let readback = $read_after;
                let ok = $check(&readback);
                if ok {
                    let _ = $restore;
                    println!("OK (set → read → verify → restore)");
                } else {
                    let _ = $restore;
                    println!("FAIL (write accepted but readback didn't match)");
                }
            }
            Err(e) => println!("WRITE_FAILED: {e}"),
        }
    }};
}

#[tokio::test]
#[ignore]
async fn verify_cat_writes() {
    let mut radio = connect();

    println!("\n=== CAT WRITE COMMAND VERIFICATION ===\n");
    println!("  {:<25} RESULT", "COMMAND");
    println!("  {}", "-".repeat(60));

    // VOX on/off
    let orig_vox = radio.get_vox().await.unwrap();
    let r = radio.set_vox(!orig_vox).await;
    match r {
        Ok(()) => {
            let rb = radio.get_vox().await.unwrap();
            if rb == !orig_vox {
                let _ = radio.set_vox(orig_vox).await;
                println!("  {:<25} OK", "SetVox");
            } else {
                let _ = radio.set_vox(orig_vox).await;
                println!("  {:<25} FAIL (readback mismatch)", "SetVox");
            }
        }
        Err(e) => println!("  {:<25} WRITE_FAILED: {e}", "SetVox"),
    }

    // VOX gain
    let orig_vg = radio.get_vox_gain().await.unwrap();
    let new_vg = VoxGain::new(if orig_vg.as_raw() == 3 { 6 } else { 3 }).unwrap();
    match radio.set_vox_gain(new_vg).await {
        Ok(()) => {
            let rb = radio.get_vox_gain().await.unwrap();
            let _ = radio.set_vox_gain(orig_vg).await;
            if rb == new_vg {
                println!("  {:<25} OK", "SetVoxGain");
            } else {
                println!("  {:<25} FAIL (readback: {rb})", "SetVoxGain");
            }
        }
        Err(e) => println!("  {:<25} WRITE_FAILED: {e}", "SetVoxGain"),
    }

    // VOX delay
    let orig_vd = radio.get_vox_delay().await.unwrap();
    let new_vd = if orig_vd == VoxDelay::MS_750 {
        VoxDelay::MS_2000
    } else {
        VoxDelay::MS_750
    };
    match radio.set_vox_delay(new_vd).await {
        Ok(()) => {
            let rb = radio.get_vox_delay().await.unwrap();
            let _ = radio.set_vox_delay(orig_vd).await;
            if rb == new_vd {
                println!("  {:<25} OK", "SetVoxDelay");
            } else {
                println!("  {:<25} FAIL (readback: {rb})", "SetVoxDelay");
            }
        }
        Err(e) => println!("  {:<25} WRITE_FAILED: {e}", "SetVoxDelay"),
    }

    // Power level
    let orig_pc = radio.get_power_level(Band::A).await.unwrap();
    let new_pc = if orig_pc == PowerLevel::High {
        PowerLevel::Low
    } else {
        PowerLevel::High
    };
    match radio.set_power_level(Band::A, new_pc).await {
        Ok(()) => {
            let rb = radio.get_power_level(Band::A).await.unwrap();
            let _ = radio.set_power_level(Band::A, orig_pc).await;
            if rb == new_pc {
                println!("  {:<25} OK", "SetPowerLevel");
            } else {
                println!("  {:<25} FAIL (readback: {rb:?})", "SetPowerLevel");
            }
        }
        Err(e) => println!("  {:<25} WRITE_FAILED: {e}", "SetPowerLevel"),
    }

    // Attenuator
    let orig_ra = radio.get_attenuator(Band::A).await.unwrap();
    match radio.set_attenuator(Band::A, !orig_ra).await {
        Ok(()) => {
            let rb = radio.get_attenuator(Band::A).await.unwrap();
            let _ = radio.set_attenuator(Band::A, orig_ra).await;
            if rb == !orig_ra {
                println!("  {:<25} OK", "SetAttenuator");
            } else {
                println!("  {:<25} FAIL", "SetAttenuator");
            }
        }
        Err(e) => println!("  {:<25} WRITE_FAILED: {e}", "SetAttenuator"),
    }

    // Dual band
    let orig_dl = radio.get_band_mode().await.unwrap();
    let next_dl = match orig_dl {
        BandMode::Dual => BandMode::Single,
        BandMode::Single => BandMode::Dual,
    };
    match radio.set_band_mode(next_dl).await {
        Ok(()) => {
            let rb = radio.get_band_mode().await.unwrap();
            let _ = radio.set_band_mode(orig_dl).await;
            if rb == next_dl {
                println!("  {:<25} OK", "SetBandMode");
            } else {
                println!("  {:<25} FAIL", "SetBandMode");
            }
        }
        Err(e) => println!("  {:<25} WRITE_FAILED: {e}", "SetBandMode"),
    }

    // LCD backlight control
    let orig_lc = radio.get_backlight_control().await.unwrap();
    let next_lc = if orig_lc == BacklightControl::Manual {
        BacklightControl::Auto
    } else {
        BacklightControl::Manual
    };
    match radio.set_backlight_control(next_lc).await {
        Ok(()) => {
            let rb = radio.get_backlight_control().await.unwrap();
            let _ = radio.set_backlight_control(orig_lc).await;
            if rb == next_lc {
                println!("  {:<25} OK", "SetBacklightControl");
            } else {
                println!("  {:<25} FAIL", "SetBacklightControl");
            }
        }
        Err(e) => println!("  {:<25} WRITE_FAILED: {e}", "SetBacklightControl"),
    }

    // Bluetooth
    let orig_bt = radio.get_bluetooth().await.unwrap();
    match radio.set_bluetooth(!orig_bt).await {
        Ok(()) => {
            let rb = radio.get_bluetooth().await.unwrap();
            let _ = radio.set_bluetooth(orig_bt).await;
            if rb == !orig_bt {
                println!("  {:<25} OK", "SetBluetooth");
            } else {
                println!("  {:<25} FAIL", "SetBluetooth");
            }
        }
        Err(e) => println!("  {:<25} WRITE_FAILED: {e}", "SetBluetooth"),
    }

    // Squelch
    let orig_sq = radio.get_squelch(Band::A).await.unwrap();
    let new_sq = SquelchLevel::new(if orig_sq.as_raw() == 3 { 5 } else { 3 }).unwrap();
    match radio.set_squelch(Band::A, new_sq).await {
        Ok(()) => {
            let rb = radio.get_squelch(Band::A).await.unwrap();
            let _ = radio.set_squelch(Band::A, orig_sq).await;
            if rb == new_sq {
                println!("  {:<25} OK", "SetSquelch");
            } else {
                println!("  {:<25} FAIL (readback: {rb})", "SetSquelch");
            }
        }
        Err(e) => println!("  {:<25} WRITE_FAILED: {e}", "SetSquelch"),
    }

    // Battery Level (read-only per KI4LAX)
    let bl = radio.get_battery_level().await.unwrap();
    println!("  {:<25} READ_ONLY (level: {bl})", "BatteryLevel");

    // Operating mode
    let orig_md = radio.get_operating_mode(Band::A).await.unwrap();
    let new_md = if orig_md == OperatingMode::Fm {
        OperatingMode::Nfm
    } else {
        OperatingMode::Fm
    };
    match radio.set_operating_mode(Band::A, new_md).await {
        Ok(()) => {
            let rb = radio.get_operating_mode(Band::A).await.unwrap();
            let _ = radio.set_operating_mode(Band::A, orig_md).await;
            if rb == new_md {
                println!("  {:<25} OK", "SetOperatingMode");
            } else {
                println!("  {:<25} FAIL (readback: {rb:?})", "SetOperatingMode");
            }
        }
        Err(e) => println!("  {:<25} WRITE_FAILED: {e}", "SetMode"),
    }

    // Frequency Down (DW sends step-down then reads back frequency)
    match radio.set_band(Band::A).await {
        Ok(()) => {}
        Err(e) => {
            println!("  {:<25} WRITE_FAILED selecting Band A: {e}", "FrequencyDown");
            let _ = radio.disconnect().await;
            return;
        }
    }
    match radio.frequency_down().await {
        Ok(frequency) => println!("  {:<25} OK (freq={frequency})", "FrequencyDown"),
        Err(e) => println!("  {:<25} WRITE_FAILED: {e}", "FrequencyDown"),
    }

    // Auto-info
    match radio.set_auto_info(true).await {
        Ok(()) => {
            let _ = radio.set_auto_info(false).await;
            println!("  {:<25} OK", "SetAutoInfo");
        }
        Err(e) => println!("  {:<25} WRITE_FAILED: {e}", "SetAutoInfo"),
    }

    let _ = radio.disconnect().await;
    println!("\n=== DONE ===");
}
