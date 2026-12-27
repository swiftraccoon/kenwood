//! Integration tests for the emulator design primitives.
use ax25_codec as _;
#[cfg(feature = "unicorn")]
use checked_newtype as _;
use dstar_gateway as _;
#[cfg(feature = "unicorn")]
use dstar_gateway_core as _;
use dstar_gateway_server as _;
use dstar_station as _;
use durable_file as _;
use flate2 as _;
#[cfg(feature = "unicorn")]
use kenwood_tmd750 as _;
#[cfg(feature = "unicorn")]
use kenwood_transport as _;
use kiss_link as _;
use kiss_tnc as _;
use mmdvm as _;
use nmea_codec as _;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use rustix as _;
use serde as _;
use serde_json as _;
use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use thiserror as _;
use tokio as _;
#[cfg(feature = "unicorn")]
use unicorn_engine as _;

#[cfg(feature = "unicorn")]
use tmd750_emu::mcu_emulator::{
    DECK_MMIO_BASE, DeckEmulator, DeckEmulatorOptions, DeckLimits, DeckMemoryLayout, DeckMemoryMap,
    DeckRegister, DeckStop, EmulationPolicy, MAX_ON_DEMAND_PAGES,
};
use tmd750_emu::{
    CaptureLog, EmuError, FakeHeadServer, FakeRoot, HeadOptions, HeadRunPlan, HeadState,
    ReplayResponder, RunnerKind, SerialExchange,
};
use tmd750_fw::firmware::{PARTITION_FIP_A, PARTITION_FIP_B};
#[cfg(feature = "unicorn")]
use tmd750_fw::mcu::GuestAddress;
#[cfg(feature = "unicorn")]
use tmd750_fw::release::FirmwareVersion;
#[cfg(feature = "unicorn")]
use tmd750_fw::testing::Release;
use tmd750_fw::testing::{boot_info, boot_metadata};
use tmd750_panel::head::{Answer, Client, Memory};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn write_file(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, data)
}

#[test]
fn fake_root_writes_devices_sysfs_and_stubs() -> TestResult {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("root");
    let fake = FakeRoot::new(&root);
    fake.create()?;
    write_file(&root.join("dev/ttySTM4"), b"existing")?;
    fake.write_devices()?;
    fake.write_sysfs()?;
    let scripts = fake.write_stubs()?;
    assert_eq!(
        std::fs::read(root.join("dev/ttySTM4"))?,
        b"existing",
        "existing device file is preserved"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("sys/class/graphics/fb0/bits_per_pixel"))?,
        "32\n",
        "framebuffer bits per pixel"
    );
    let (adc, backlight) = if cfg!(windows) {
        ("iio%3Adevice1", "pwm%3A%3Akey_backlight")
    } else {
        ("iio:device1", "pwm::key_backlight")
    };
    assert_eq!(
        std::fs::read_to_string(root.join("sys/bus/iio/devices").join(adc).join("name"))?,
        "adc@0\n",
        "ADC device name"
    );
    assert_eq!(
        std::fs::read_to_string(
            root.join("sys/class/leds")
                .join(backlight)
                .join("brightness")
        )?,
        "0\n",
        "key backlight brightness"
    );
    assert!(
        scripts.iter().any(|path| path.ends_with("wpa_cli")),
        "wpa_cli stub exists"
    );
    assert!(
        root.join("usr/sbin/wl").is_file(),
        "absolute wl stub exists"
    );
    let script = std::fs::read_to_string(root.join("usr/local/bin/wpa_cli"))?;
    assert!(script.contains("wpa_cli"), "stub logs its name");
    assert!(script.contains("commands.log"), "stub logs to commands.log");
    Ok(())
}

#[test]
fn head_plan_renders_all_runners() -> TestResult {
    let temp = tempfile::tempdir()?;
    std::fs::create_dir(temp.path().join("rootfs"))?;
    for (runner, needle) in [
        (RunnerKind::QemuArm, "qemu-arm -L"),
        (RunnerKind::Proot, "proot -q qemu-arm -R"),
        (RunnerKind::Chroot, "chroot"),
    ] {
        let options = HeadOptions {
            runner,
            root: temp.path().join(format!("{runner:?}")),
            sysroot: temp.path().join("rootfs"),
            ..HeadOptions::default()
        };
        let plan = HeadRunPlan::prepare(&options)?;
        let rendered = plan.render();
        assert!(
            rendered.contains(needle),
            "runner {runner:?} renders {needle}"
        );
        assert!(
            plan.runner()
                .env()
                .get("PATH")
                .is_some_and(|path| path.contains("usr/local/bin")),
            "stub bin is on PATH"
        );
        assert!(
            plan.runner().env().contains_key("TMD750_EMU_LOG"),
            "stub log is configured"
        );
    }
    Ok(())
}

#[test]
fn full_system_plan_renders_virt_command() -> TestResult {
    let plan = tmd750_emu::FullSystemPlan::virt(
        PathBuf::from("/tmp/rootfs.img"),
        PathBuf::from("/tmp/kernel.img"),
    )?;
    let argv = plan.argv();
    assert!(argv.contains(&"virt".to_owned()), "virt machine");
    assert!(
        argv.iter()
            .any(|argument| argument.contains("file=/tmp/rootfs.img")),
        "rootfs drive"
    );
    let rendered = plan.render();
    let _command = rendered
        .strip_prefix("qemu-system-arm -M virt")
        .ok_or("missing qemu-system-arm prefix")?;
    Ok(())
}

/// A deck image with `code` 0x100000 bytes after the start of the payload. The
/// reset vector loads `entry`.
#[cfg(feature = "unicorn")]
fn deck_image(entry: u32, code: &[u8]) -> Vec<u8> {
    let mut section = vec![0; 0x0010_0000];
    section.extend(code);
    let release = Release {
        sections: [section, Vec::new(), Vec::new()],
        entry,
        ..Release::new(FirmwareVersion::V102)
    };
    release.deck_image()
}

#[cfg(feature = "unicorn")]
#[test]
fn deck_emulator_executes_arm_code() -> TestResult {
    // mov r0, #42; str r0, [r1]; b .
    let code = [0xE3A0_002A_u32, 0xE581_0000, 0xEAFF_FFFE].map(u32::to_le_bytes);
    let image = deck_image(0x0010_0000, code.as_flattened());
    let options =
        DeckEmulatorOptions::new(DeckMemoryMap::probe()).with_policy(EmulationPolicy::Exploratory);
    let mut emulator = DeckEmulator::with_options(&image, options)?;
    emulator.set_register(DeckRegister::R1, 0x2000)?;
    let run = emulator.run(2)?;
    assert_eq!(run.stop, DeckStop::InstructionLimit, "two instructions");
    assert_eq!(run.registers.r0, 42, "r0 value");
    assert_eq!(run.instructions, 2, "instruction count");
    assert_eq!(
        emulator.read_memory(GuestAddress::new(0x2000), 4)?,
        42_u32.to_le_bytes(),
        "memory write"
    );
    emulator.set_register(DeckRegister::Pc, 0x0010_0000)?;
    emulator.set_register(DeckRegister::R1, u32::try_from(DECK_MMIO_BASE.get())?)?;
    let run = emulator.run(2)?;
    assert_eq!(run.mmio_writes.len(), 1, "MMIO write count");
    let write = run.mmio_writes.first().ok_or("missing MMIO write")?;
    assert_eq!(write.address, DECK_MMIO_BASE, "MMIO address");
    assert_eq!(write.value, 42, "MMIO value");
    emulator.set_register(DeckRegister::Pc, 0x0010_0000)?;
    emulator.set_register(DeckRegister::R3, 0x3000_0000)?;
    // ldr r2, [r3]; b .
    emulator.write_memory(
        GuestAddress::new(0x0010_0000),
        &0xE593_2000_u32.to_le_bytes(),
    )?;
    let run = emulator.run(1)?;
    assert_eq!(run.registers.r2, 0, "unmapped read returns zero");
    assert_eq!(run.unmapped.len(), 1, "unmapped access count");
    let access = run.unmapped.first().ok_or("missing unmapped access")?;
    assert_eq!(
        access.address,
        GuestAddress::new(0x3000_0000),
        "unmapped address"
    );
    Ok(())
}

#[cfg(feature = "unicorn")]
#[test]
fn deck_emulator_executes_thumb_code() -> TestResult {
    // movs r0, #42; b .
    let code = [0x202A_u16, 0xE7FE].map(u16::to_le_bytes);
    // Bit zero of the reset vector's target selects Thumb state.
    let image = deck_image(0xC010_0001, code.as_flattened());
    let mut emulator = DeckEmulator::new(&image)?;
    let run = emulator.run(1)?;
    assert_eq!(run.stop, DeckStop::InstructionLimit, "thumb run");
    assert_eq!(run.registers.r0, 42, "thumb r0");
    Ok(())
}

#[cfg(feature = "unicorn")]
#[test]
fn deck_options_checked_construction_boundaries() -> TestResult {
    let limits = DeckLimits::new(1)?.with_max_on_demand_pages(MAX_ON_DEMAND_PAGES)?;
    assert_eq!(limits.max_instructions(), 1, "minimum instruction budget");
    assert_eq!(
        limits.max_on_demand_pages(),
        MAX_ON_DEMAND_PAGES,
        "page limit"
    );
    assert!(
        DeckLimits::new(0).is_err(),
        "zero instruction budget rejected"
    );
    assert!(
        limits
            .with_max_on_demand_pages(MAX_ON_DEMAND_PAGES + 1)
            .is_err(),
        "mapping limit rejected"
    );
    let layout = DeckMemoryLayout {
        load_address: GuestAddress::new(0xFFFF_E000),
        memory_size: 0x1000,
        stack_top: GuestAddress::new(0xFFFF_F000),
        ..DeckMemoryMap::probe().layout()
    };
    let map = DeckMemoryMap::new(layout)?;
    assert_eq!(map.memory_size(), 0x1000, "custom map size");
    assert!(
        DeckMemoryMap::new(DeckMemoryLayout {
            load_address: GuestAddress::new(0xFFFF_E001),
            ..layout
        })
        .is_err(),
        "misaligned load address rejected"
    );
    let options = DeckEmulatorOptions::new(map)
        .with_limits(limits)
        .with_thumb(true)?
        .with_entry(GuestAddress::new(0x0010_0002))?;
    assert_eq!(
        options.entry(),
        Some(GuestAddress::new(0x0010_0002)),
        "thumb entry"
    );
    assert!(
        options.with_thumb(false).is_err(),
        "Thumb-only entry cannot switch to ARM"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn head_plan_executes_runner() -> TestResult {
    let temp = tempfile::tempdir()?;
    std::fs::create_dir(temp.path().join("rootfs"))?;
    let options = HeadOptions {
        runner: RunnerKind::QemuArm,
        externally_isolated: true,
        qemu: PathBuf::from("/bin/echo"),
        sysroot: temp.path().join("rootfs"),
        root: temp.path().join("root"),
        program: "hello".to_owned(),
        args: vec!["world".to_owned()],
        ..HeadOptions::default()
    };
    let plan = HeadRunPlan::prepare(&options)?;
    let result = plan.execute()?;
    assert!(result.success, "echo success");
    assert!(
        result.stdout.contains("hello world"),
        "echo output: {}",
        result.stdout
    );
    Ok(())
}

#[test]
fn fake_head_server_serves_commands() -> TestResult {
    let mut server = FakeHeadServer::new(HeadState::default());
    let ping = server.handle_line("cpuping p")?;
    assert_eq!(
        ping.first().map(String::as_str),
        Some("cpuping_r OK,P,V1.02.000"),
        "cpuping reply"
    );
    let _write = server.handle_line("memw p 1000 32 12345678")?;
    let read = server.handle_line("memr p 1000 32 1")?;
    assert_eq!(
        read.first().map(String::as_str),
        Some("memr_r OK,P,00001000,12345678"),
        "memr reply"
    );
    let dump = server.handle_line("memd p 1000 8 4")?;
    assert_eq!(
        dump.first().map(String::as_str),
        Some("memd_r OK,P,00001000,78,56,34,12"),
        "memd reply"
    );
    let _sdwrite = server.handle_line("sdwrite p 1 2")?;
    let sdread = server.handle_line("sdread p 1")?;
    assert_eq!(
        sdread.first().map(String::as_str),
        Some("sdread_r OK,P,data-2"),
        "sdread reply"
    );
    let gps = server.handle_line("gpsstart m")?;
    assert_eq!(gps.first().map(String::as_str), Some("m,OK"), "GPS reply");
    let audio = server.handle_line("audio p 3 120")?;
    assert_eq!(
        audio.first().map(String::as_str),
        Some("audio_r OK,P"),
        "audio reply"
    );
    let exit = server.handle_line("exit")?;
    assert!(exit.is_empty(), "exit has no reply");
    assert!(server.state().exited(), "server exited");
    Ok(())
}

#[test]
fn fake_head_server_serves_stream() -> TestResult {
    let mut server = FakeHeadServer::new(HeadState::default());
    let input = Cursor::new(b"cpuping p\r\nexit\r\n".to_vec());
    let mut output = Vec::new();
    server.serve(input, &mut output)?;
    let text = String::from_utf8(output)?;
    assert!(
        text.contains("cpuping_r OK,P,V1.02.000\r\n"),
        "stream reply"
    );
    Ok(())
}

#[test]
fn a_client_reads_the_answers_of_the_fake_head_server() -> TestResult {
    let mut server = FakeHeadServer::new(HeadState::default());
    let mut client = Client::new();
    let mut dumped = vec![0x78, 0x56, 0x34, 0x12];
    dumped.resize(18, 0);
    for (line, answer) in [
        ("cpuping p", Answer::Version("1.02.000".to_owned())),
        ("memw p 1000 32 12345678", Answer::Done),
        (
            "memr p 1000 16 2",
            Answer::Memory(Memory {
                address: 0x1000,
                values: vec![0x5678, 0x1234],
            }),
        ),
        (
            "memd p 1000 8 12",
            Answer::Memory(Memory {
                address: 0x1000,
                values: dumped,
            }),
        ),
        ("sdmnt p", Answer::Done),
        ("sdwrite p 1 2", Answer::Done),
        ("sdread p 1", Answer::File("data-2".to_owned())),
        ("sdnmnt p", Answer::Done),
        ("gpsstart p", Answer::Done),
        ("gpsstart p", Answer::Done),
        ("gpsrcv p 0", Answer::Done),
        ("gpscmd m status", Answer::Done),
        ("gpsstop m", Answer::Done),
        ("audio p 3 120", Answer::Done),
        ("exit", Answer::Done),
    ] {
        let request = client.send(line.parse()?);
        let mut reply = Vec::new();
        server.serve(request.as_slice(), &mut reply)?;
        client.receive(&reply);
        assert_eq!(client.answer()?, Some(answer), "answer to {line}");
    }
    assert!(server.state().exited(), "the server has ended");
    Ok(())
}

#[test]
fn capture_log_round_trips_and_replays() -> TestResult {
    let mut log = CaptureLog::new();
    log.push(SerialExchange::new(
        Some("ping".to_owned()),
        b"ping",
        b"pong",
    )?)?;
    let jsonl = log.to_jsonl()?;
    let parsed = CaptureLog::from_jsonl(&jsonl)?;
    assert_eq!(parsed, log, "JSONL round trip");
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("capture.jsonl");
    log.write_to_file(&path)?;
    let from_file = CaptureLog::read_from_file(&path)?;
    assert_eq!(from_file, log, "capture file round trip");
    let mut responder = ReplayResponder::new(&log)?;
    assert_eq!(
        responder.respond(b"ping"),
        Some(b"pong".as_slice()),
        "replayed response"
    );
    assert_eq!(responder.remaining(), 0, "all exchanges consumed");
    responder.reset();
    assert_eq!(responder.remaining(), 1, "reset restores cursor");
    assert_eq!(responder.respond(b"other"), None, "unknown request");
    let bad = "{\"label\":null,\"request_hex\":\"zz\",\"response_hex\":\"\"}\n";
    assert!(
        matches!(CaptureLog::from_jsonl(bad), Err(EmuError::InvalidHex(_))),
        "invalid hex in capture log is rejected"
    );
    Ok(())
}

#[test]
fn emmc_harness_builds_update_plan_and_reads_boot_data() -> TestResult {
    let temp = tempfile::tempdir()?;
    let work = temp.path().join("work");
    let harness = tmd750_emu::EmmcHarness::new(BTreeMap::new(), &work);
    let plan = harness.update_plan();
    assert_eq!(plan.len(), 6, "six update stages");
    let first = plan.first().ok_or("missing stage 0")?;
    assert_eq!(
        first.stage().partition_a(),
        PARTITION_FIP_A,
        "stage 0 side A"
    );
    assert_eq!(
        first.stage().partition_b(),
        PARTITION_FIP_B,
        "stage 0 side B"
    );
    assert_eq!(
        first.image_a(),
        work.join("mmcblk1p3.img"),
        "stage 0 side A image path"
    );
    assert_eq!(
        first.image_b(),
        work.join("mmcblk1p4.img"),
        "stage 0 side B image path"
    );
    assert!(!work.exists(), "planning leaves the work directory absent");
    write_file(&work.join("mmcblk1p1.img"), &boot_metadata(0, 1))?;
    let parsed = harness.read_boot_metadata()?;
    assert_eq!(parsed.version(), 2, "metadata version");
    assert_eq!(parsed.active_index(), 0, "active index");
    assert_eq!(parsed.previous_active_index(), 1, "previous index");
    let versions = [["V1.02.000"; 6], ["V1.00.000"; 6]];
    write_file(&work.join("mmcblk1p10.img"), &boot_info(1, versions))?;
    let parsed = harness.read_boot_info()?;
    assert_eq!(parsed.boot_side(), 1, "boot side");
    assert_eq!(*parsed.versions(), versions, "versions of both sides");
    Ok(())
}
