// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! Everything that this crate and `kenwood-thd75` both state about the radio.
//!
//! The library does not depend on `kenwood-thd75` and holds its own copy of the
//! commands, frames, identities and memory offsets that Lodestar needs. A test
//! that fails here says that one of the two crates was changed alone. The menu
//! registry of `kenwood-thd75` is generated, so for an offset it is the one to
//! believe.

use kenwood_thd75::memory::{MCP_D75_SCHEMA_FIRMWARE_IDENTITIES, MCP_D75_SCHEMA_MODEL, menu_field};
use kenwood_thd75::protocol::programming::{
    ACK, ENTER_PROGRAMMING, ENTER_RESPONSE, EXIT, MAX_WRITABLE_PAGE, McpPage as RadioPage,
    PAGE_SIZE, TOTAL_PAGES, W_RESPONSE_SIZE, WritableMcpPage, build_read_command,
    build_write_command, parse_page_read_response,
};
use kenwood_thd75::protocol::{Command, Response, parse, serialize};
use kenwood_thd75::types::{DvGatewayMode, PcOutputInterface as RadioInterface};

use crate::cat::{CatCommand, CatResponse, encode_cat, parse_cat_line};
use crate::mcp::{
    McpError, McpPage, PcOutputInterface, build_enter_cmd, build_exit_cmd, build_read_page_cmd,
    mcp_d75_schema_target, mcp_replies, reflector_terminal_settings,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Page data in which every byte differs from its neighbours.
fn counting_data() -> [u8; PAGE_SIZE] {
    let mut data = [0; PAGE_SIZE];
    for (slot, value) in data.iter_mut().zip(0..=u8::MAX) {
        *slot = value;
    }
    data
}

#[test]
fn cat_queries_are_the_same() {
    for (ours, theirs) in [
        (CatCommand::Identify, Command::GetRadioId),
        (CatCommand::FirmwareVersion, Command::GetFirmwareVersion),
    ] {
        assert_eq!(encode_cat(ours), serialize(&theirs), "{ours:?}");
    }
}

#[test]
fn cat_answers_are_read_alike() -> TestResult {
    let accepted = std::iter::once(format!("ID {MCP_D75_SCHEMA_MODEL}")).chain(
        MCP_D75_SCHEMA_FIRMWARE_IDENTITIES
            .iter()
            .map(|identity| format!("FV {identity}")),
    );
    for line in accepted.chain(["?".to_owned(), "N".to_owned()]) {
        let theirs = match parse(line.as_bytes())? {
            Response::RadioId { model } => CatResponse::Identify {
                model: model.as_str().to_owned(),
            },
            Response::FirmwareVersion { version } => CatResponse::FirmwareVersion {
                version: version.as_str().to_owned(),
            },
            Response::Error => CatResponse::Unknown,
            Response::NotAvailableInCurrentMode => CatResponse::NotAvailableInMode,
            other => return Err(format!("{line}: {other:?}").into()),
        };
        assert_eq!(parse_cat_line(line.clone().into_bytes()), theirs, "{line}");
    }
    Ok(())
}

#[test]
fn the_same_radios_are_accepted() {
    let target = mcp_d75_schema_target();
    assert_eq!(target.model, MCP_D75_SCHEMA_MODEL, "model");
    assert_eq!(
        target.firmware_identities, MCP_D75_SCHEMA_FIRMWARE_IDENTITIES,
        "firmware"
    );
}

#[test]
fn programming_mode_starts_and_ends_with_the_same_bytes() {
    let replies = mcp_replies();
    assert_eq!(build_enter_cmd(), ENTER_PROGRAMMING, "start");
    assert_eq!(replies.enter, ENTER_RESPONSE, "answer to the start");
    assert_eq!(build_exit_cmd(), [EXIT], "end");
    assert_eq!(replies.acknowledgement, ACK, "acknowledgement");
}

#[test]
fn every_page_is_requested_with_the_same_command() -> TestResult {
    for page in 0..TOTAL_PAGES {
        assert_eq!(
            build_read_page_cmd(page),
            build_read_command(RadioPage::new(page)?),
            "page {page}"
        );
    }
    Ok(())
}

#[test]
fn the_same_pages_are_written_with_the_same_frame() -> TestResult {
    let data = counting_data();
    for page in 0..=u16::MAX {
        let ours = McpPage::new(page, data.to_vec())?.write_command();
        let theirs = WritableMcpPage::new(page)
            .map(|page| build_write_command(page, &data))
            .map_err(|_| McpError::FactoryCalibrationPage {
                page,
                max: MAX_WRITABLE_PAGE,
            });
        assert_eq!(ours, theirs, "page {page}");
    }
    Ok(())
}

/// What a crate reads from a page frame: the page and its data, or nothing.
type PageContent = Option<(u16, Vec<u8>)>;

fn read_by_both(frame: &[u8]) -> (PageContent, PageContent) {
    let ours = McpPage::parse(frame.to_vec())
        .map(|page| (page.page(), page.data()))
        .ok();
    let theirs = parse_page_read_response(frame)
        .map(|(page, data)| (page.as_raw(), data.to_vec()))
        .ok();
    (ours, theirs)
}

#[test]
fn page_frames_are_read_alike() -> TestResult {
    assert_eq!(
        usize::try_from(mcp_replies().page_frame_size)?,
        W_RESPONSE_SIZE,
        "size of a page frame"
    );

    let mut frame = build_write_command(WritableMcpPage::new(0x1C)?, &counting_data());
    for page in 0..TOTAL_PAGES {
        frame
            .get_mut(1..3)
            .ok_or("page address")?
            .copy_from_slice(&page.to_be_bytes());
        let (ours, theirs) = read_by_both(&frame);
        assert_eq!(ours, Some((page, counting_data().to_vec())), "page {page}");
        assert_eq!(ours, theirs, "page {page}");
    }

    for size in 0..=W_RESPONSE_SIZE + 1 {
        let mut bytes = frame.clone();
        bytes.resize(size, 0);
        let (ours, theirs) = read_by_both(&bytes);
        assert_eq!(ours.is_some(), size == W_RESPONSE_SIZE, "{size} bytes");
        assert_eq!(ours, theirs, "{size} bytes");
    }

    // The marker and the offset; bytes 1 and 2 hold the page.
    for position in [0, 3, 4] {
        for value in 0..=u8::MAX {
            let mut bytes = frame.clone();
            *bytes.get_mut(position).ok_or("header")? = value;
            let (ours, theirs) = read_by_both(&bytes);
            assert_eq!(ours, theirs, "byte {position} is 0x{value:02X}");
        }
    }
    Ok(())
}

#[test]
fn terminal_mode_changes_the_same_settings() -> TestResult {
    let interface = menu_field("radio.DvGatewayInterface").ok_or("Menu 985")?;
    let mode = menu_field("dv.DvGatewayModeDvGateway").ok_or("Menu 650")?;
    for (ours, theirs) in [
        (PcOutputInterface::Usb, RadioInterface::Usb),
        (PcOutputInterface::Bluetooth, RadioInterface::Bluetooth),
    ] {
        let settings = reflector_terminal_settings(ours);
        assert_eq!(
            usize::from(settings.interface_offset),
            interface.descriptor.offset,
            "offset of the interface"
        );
        assert_eq!(settings.interface_value, theirs as u8, "{ours:?}");
        assert_eq!(
            usize::from(settings.mode_offset),
            mode.descriptor.offset,
            "offset of the mode"
        );
        assert_eq!(
            settings.mode_value,
            u8::from(DvGatewayMode::ReflectorTerminal),
            "value of the mode"
        );
        assert_eq!(
            mode.option(settings.mode_value.into())
                .and_then(|option| option.label),
            Some("Reflector Terminal Mode"),
            "name of the mode"
        );
    }
    Ok(())
}
