#![no_main]
//! Checks exact file and channel-name round trips for all three `.d75` header
//! variants.

use kenwood_thd75::RadioConfig;
use kenwood_thd75::file::{ConfigFileModel, HEADER_SIZE, MODEL_IDENTIFIER_SIZE};
use kenwood_thd75::protocol::programming::{
    CHANNEL_FLAGS_START, CHANNEL_NAMES_START, FLAG_EMPTY, FLAG_RECORD_SIZE, NAME_ENTRY_SIZE,
    PAGE_SIZE, TOTAL_SIZE,
};
use kenwood_thd75::types::RegularChannel;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let [model, hi, lo, payload @ ..] = data else {
        return;
    };
    let model = match model % 3 {
        0 => ConfigFileModel::ThD75A,
        1 => ConfigFileModel::ThD75E,
        _ => ConfigFileModel::RegionNeutral,
    };
    let number = u16::from_be_bytes([*hi, *lo]) % (RegularChannel::MAX + 1);
    let Ok(channel) = RegularChannel::new(number) else {
        unreachable!("the slot is within the regular channel table")
    };

    // Expand compact inputs so the parser reaches the complete image and all 1,000
    // slots.
    let mut file = vec![0_u8; HEADER_SIZE + TOTAL_SIZE];
    let (header, image) = file.split_at_mut(HEADER_SIZE);
    let (identifier, metadata) = header.split_at_mut(MODEL_IDENTIFIER_SIZE);
    identifier.copy_from_slice(&model.identifier());
    for (out, &input) in metadata.iter_mut().zip(payload) {
        *out = input;
    }
    let flags = usize::from(CHANNEL_FLAGS_START) * PAGE_SIZE;
    for marker in image
        .iter_mut()
        .skip(flags)
        .step_by(FLAG_RECORD_SIZE)
        .take(RegularChannel::COUNT)
    {
        *marker = FLAG_EMPTY;
    }
    let offset =
        usize::from(CHANNEL_NAMES_START) * PAGE_SIZE + usize::from(channel) * NAME_ENTRY_SIZE;
    let mut name = [0_u8; NAME_ENTRY_SIZE];
    for (out, &input) in name.iter_mut().zip(payload) {
        *out = b' ' + input % 95;
    }
    let (_, names) = image.split_at_mut(offset);
    names.split_at_mut(NAME_ENTRY_SIZE).0.copy_from_slice(&name);

    let parsed = RadioConfig::from_bytes(&file);
    assert!(
        parsed.is_ok(),
        "a complete empty-channel configuration must decode"
    );
    if let Ok(config) = parsed {
        assert_eq!(config.header().model(), model, "the model must survive");
        assert!(
            config
                .memory_image()
                .channels()
                .name(channel)
                .is_ok_and(|decoded| decoded.to_wire_bytes() == name),
            "the display name must remain at channel {number}"
        );
        assert!(
            config.to_bytes() == file,
            "the complete file must round-trip"
        );
    }
});
