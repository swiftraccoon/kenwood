//! What a configuration holds, how it is compared and what is written of it.

use std::cell::Cell;

use kenwood_schema::{CodecSpec, FieldCodec};

use super::fixture::{filled, identity, standard, whole};
use super::*;
use crate::file::{D750Header, D750Layout};
use crate::memory::rx_history::RxHistory;
use crate::memory::vfo::{VfoBand, VfoMemory};
use crate::protocol::mcp::regions::{
    ACCESS_POINT_LIST, APRS_MESSAGES, APRS_STATIONS, PAIRED_DEVICE_LIST, POSITION_MEMORY,
    startup_picture, writable_regions,
};
use crate::settings::fixture::factory;
use crate::settings::{Setting, Settings};
use crate::types::{Band, FirmwareIdentity, RadioModel, TuningMode};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn page(address: u32, length: usize) -> Result<Page, ValidationError> {
    Page::new(Address::new(address)?, length)
}

/// The radio of the fixtures with another firmware or another type.
fn other_identity(firmware: &str, radio_type: &str) -> Result<Identity, ValidationError> {
    Ok(Identity {
        model: RadioModel::TmD750,
        firmware: FirmwareIdentity::new(firmware)?,
        radio_type: RadioType::new(radio_type)?,
    })
}

#[test]
fn pages_that_follow_one_another_are_one_region() -> TestResult {
    let configuration = Configuration::from_pages(
        identity()?,
        [
            (page(0x1_0100, 256)?, vec![2; 256]),
            (page(0x1_0000, 256)?, vec![1; 256]),
            (page(0x2_0000, 16)?, vec![3; 16]),
        ],
    )?;
    assert_eq!(configuration.identity(), &identity()?, "the radio");
    assert_eq!(
        configuration.pages().collect::<Vec<_>>(),
        [
            (page(0x1_0000, 256)?, &[1; 256][..]),
            (page(0x1_0100, 256)?, &[2; 256][..]),
            (page(0x2_0000, 16)?, &[3; 16][..]),
        ],
        "the pages are in address order"
    );
    assert_eq!(
        configuration.regions().collect::<Vec<_>>(),
        [
            Region::new(0x1_0000, 0x1_0200)?,
            Region::new(0x2_0000, 0x2_0010)?
        ],
        "two pages without a gap are one region"
    );
    assert_eq!(
        configuration.bytes(Region::new(0x1_00FF, 0x1_0101)?)?,
        [1, 2],
        "a range may lie in two pages"
    );
    assert_eq!(
        configuration.bytes(Region::new(0x2_000F, 0x2_0010)?)?,
        [3],
        "the last byte"
    );
    for region in [
        Region::new(0x1_01FF, 0x1_0201)?,
        Region::new(0x1_FFFF, 0x2_0001)?,
        Region::new(0x2_0000, 0x2_0011)?,
        Region::new(0x3_0000, 0x3_0001)?,
        Region::new(0, 1)?,
    ] {
        assert_eq!(
            configuration.bytes(region),
            Err(NotRead { region }),
            "one byte that was not read is enough"
        );
        assert_eq!(
            configuration.clone().bytes_mut(region),
            Err(NotRead { region }),
            "nor is such a byte changed"
        );
        assert!(!configuration.covers(region), "{region:?}");
    }
    assert!(!configuration.is_standard(), "three pages are no backup");
    assert_eq!(
        NotRead {
            region: Region::new(0x1_0000, 0x1_0001)?
        }
        .to_string(),
        "bytes 65536..65537 were not all read",
        "the message names the bytes"
    );
    Ok(())
}

#[test]
fn changed_bytes_stay_in_their_place() -> TestResult {
    let mut configuration = whole(0)?;
    let region = Region::new(0x1_00FE, 0x1_0102)?;
    configuration
        .bytes_mut(region)?
        .copy_from_slice(&[1, 2, 3, 4]);
    assert_eq!(configuration.bytes(region)?, [1, 2, 3, 4], "what was put");
    assert_eq!(
        configuration.bytes(Region::new(0x1_00FD, 0x1_0103)?)?,
        [0, 1, 2, 3, 4, 0],
        "the bytes around it stay"
    );
    Ok(())
}

#[test]
fn pages_are_taken_until_one_does_not_fit() -> TestResult {
    let whole = page(0x1_0000, 256)?;
    for (first, second, after) in [
        (whole, page(0x1_0080, 16)?, 2),
        (page(0x1_0080, 16)?, whole, 2),
        (whole, whole, 2),
        (page(0x1_00FF, 2)?, whole, 2),
    ] {
        let taken = Cell::new(0);
        let pages = [first, second, page(0x2_0000, 1)?]
            .into_iter()
            .inspect(|_| taken.set(taken.get() + 1))
            .map(|page| (page, vec![0; page.len()]));
        assert_eq!(
            Configuration::from_pages(identity()?, pages).err(),
            Some(ConfigurationError::PageOverlap { page: second }),
            "{first:?} and {second:?}"
        );
        assert_eq!(taken.get(), after, "the page after that is not looked at");
    }
    for actual in [0, 255, 257] {
        let taken = Cell::new(0);
        let pages = [whole, page(0x2_0000, 1)?]
            .into_iter()
            .inspect(|_| taken.set(taken.get() + 1))
            .map(|page| (page, vec![0; actual]));
        assert_eq!(
            Configuration::from_pages(identity()?, pages).err(),
            Some(ConfigurationError::PageLength {
                page: whole,
                actual
            }),
            "{actual} bytes do not fill a page of 256"
        );
        assert_eq!(taken.get(), 1, "the page after that is not looked at");
    }
    Ok(())
}

#[test]
fn a_file_counts_as_read_where_it_must_hold_something() -> TestResult {
    let history = RxHistory::regions();
    let other_histories = [TxHistory::regions(), LinkHistory::regions()].concat();
    let positions = Region::new(0x2_3400, 0x2_4D00)?;
    let lists = [PAIRED_DEVICE_LIST, ACCESS_POINT_LIST];
    let aprs = [APRS_STATIONS, APRS_MESSAGES].concat();
    let parts = POSITION_MEMORY.into_iter().chain(lists).chain(aprs);
    let parts: Vec<Region> = parts.chain(history).chain(other_histories).collect();
    let pictures = Profile::ALL.map(startup_picture);
    for (layout, firmware) in [(D750Layout::Program, "1.00"), (D750Layout::Radio, "1.02")] {
        let header = D750Header::new(layout, &identity()?)?;
        let mut image = vec![0xFF; layout.image_size()];
        let blank = Configuration::from_d750(&D750File::new(header.clone(), image.clone())?)?;
        assert_eq!(
            blank.identity(),
            &other_identity(firmware, "K,2,1")?,
            "the header names the radio"
        );
        assert!(blank.is_standard(), "{layout:?}: the standard regions");
        for region in parts.iter().chain(&pictures) {
            assert!(
                !blank.covers(Region::new(region.start(), region.start() + 1)?),
                "{layout:?}: {region:?} holds one value only"
            );
        }

        let last = |region: Region| region.end() as usize - 1;
        let [paired, networks] = lists;
        let ([.., stations], [.., messages]) = (APRS_STATIONS, APRS_MESSAGES);
        let records = [POSITION_MEMORY[1], positions, stations, messages];
        for region in records.into_iter().chain([paired, networks]) {
            *image.get_mut(last(region)).ok_or("a stored byte")? = 0;
        }
        if layout == D750Layout::Program {
            let picture = last(startup_picture(Profile::Pm3));
            *image.get_mut(picture).ok_or("a byte of a picture")? = 0;
        }
        let stored = Configuration::from_d750(&D750File::new(header, image)?)?;
        for region in &parts {
            assert!(
                stored.covers(*region),
                "{layout:?}: {region:?} belongs to a part that holds something"
            );
        }
        for profile in Profile::ALL {
            assert_eq!(
                stored.covers(startup_picture(profile)),
                layout == D750Layout::Program && profile == Profile::Pm3,
                "{layout:?}: the picture of {profile}"
            );
        }
        assert_eq!(
            stored.stored(positions.end() - 2, 2)?,
            [0xFF, 0],
            "the bytes are those of the file"
        );
    }
    Ok(())
}

#[test]
fn what_an_import_would_overwrite_is_named() -> TestResult {
    let missing = |regions: &[Region]| -> Result<Vec<(u32, u32)>, Box<dyn std::error::Error>> {
        let missing = filled(regions, 0)?.missing_for_import();
        let spans = missing.iter().map(|region| (region.start(), region.end()));
        Ok(spans.collect())
    };
    assert_eq!(missing(&card_import())?, [], "all that the radio takes");
    assert_eq!(whole(0)?.missing_for_import(), []);
    let nothing = card_import();
    let nothing: Vec<_> = nothing
        .iter()
        .map(|part| (part.start(), part.end()))
        .collect();
    assert_eq!(missing(&[Region::new(0x1_FB00, 0x2_0000)?])?, nothing);

    let standard = missing(&menu_regions())?;
    assert_eq!(
        standard.get(..5).ok_or("the first missing parts")?,
        [
            (6, 8),
            (0x4_C000, 0x4_CD00),
            (0x4_CF00, 0x4_D400),
            (0x4_DD00, 0x4_E000),
            (0x5_1100, 0x5_1400),
        ],
        "a standard backup"
    );
    let with_lists = [menu_regions(), POSITION_MEMORY.to_vec()].concat();
    let with_lists = missing(&with_lists)?;
    assert_eq!(
        with_lists.get(..3).ok_or("the parts after the channels")?,
        [(6, 8), (0x4_D000, 0x4_D400), (0x4_DD00, 0x4_E000)],
        "the position memory was read"
    );
    Ok(())
}

#[test]
fn a_file_has_to_name_its_radio() -> TestResult {
    let layout = D750Layout::Radio;
    let mut bytes = *D750Header::new(layout, &identity()?)?.as_bytes();
    bytes
        .get_mut(128..131)
        .ok_or("the type in the header")?
        .fill(0);
    let file = D750File::new(D750Header::try_from(bytes)?, vec![0; layout.image_size()])?;
    let result = Configuration::from_d750(&file);
    assert!(
        matches!(result, Err(ConfigurationError::FileHeader(_))),
        "{result:?}"
    );
    Ok(())
}

#[test]
fn each_profile_has_its_own_value_of_a_field() -> TestResult {
    let meter = FieldDescriptor::per_profile(
        "test.Meter",
        328_995,
        PROFILE_STRIDE,
        FieldCodec::new(CodecSpec::Byte { min: 0, max: 2 })?,
    );
    let mut memory = whole(0xFF)?;
    memory.set_field(&meter, Some(Profile::Pm4), FieldValue::Unsigned(2))?;
    assert_eq!(
        memory.field(&meter, Some(Profile::Pm4))?,
        DecodedFieldValue::Unsigned(2),
        "the changed one"
    );
    assert_eq!(
        memory.field(&meter, Some(Profile::PmOff))?,
        DecodedFieldValue::Unsigned(0xFF),
        "a value that the menu does not offer is returned too"
    );
    let mut expected = whole(0xFF)?;
    expected.put(328_995 + 4 * PROFILE_STRIDE, &[2])?;
    assert_eq!(memory, expected, "no other byte changed");
    assert_eq!(
        memory.field(&meter, None),
        Err(SchemaError::ProfileRequired {
            field: "test.Meter"
        }),
        "which one?"
    );
    Ok(())
}

#[test]
fn a_field_that_was_not_read_is_neither_shown_nor_changed() -> TestResult {
    let number = FieldDescriptor::new(
        "test.Number",
        46,
        FieldCodec::new(CodecSpec::Bytes { len: 4 })?,
    );
    let mut memory = filled(&[Region::new(8, 48)?], 0)?;
    let before = memory.clone();
    let not_read = SchemaError::NotRead {
        field: "test.Number",
        source: NotRead {
            region: Region::new(46, 50)?,
        },
    };
    assert_eq!(
        memory.field(&number, None),
        Err(not_read.clone()),
        "two of its bytes are missing"
    );
    assert_eq!(
        not_read.to_string(),
        "field test.Number: bytes 46..50 were not all read",
        "the message names the field and its bytes"
    );
    assert_eq!(
        memory.set_field(&number, None, FieldValue::Bytes(&[1; 4])),
        Err(not_read),
        "a change needs them too"
    );
    assert_eq!(memory, before, "the bytes that were read stay as they were");
    Ok(())
}

/// The whole memory, with other bytes in each profile, and in a part of the
/// pictures.
fn with_different_profiles() -> Result<Configuration, Box<dyn std::error::Error>> {
    let mut memory = whole(0)?;
    for region in [0x5_0000..0x5_C000, 0x6_0000..0x7_0000] {
        for address in region {
            memory.put(address, &[u8::try_from(address * 7 % 251)?])?;
        }
    }
    Ok(memory)
}

/// A profile has 8,192 bytes, 16 of them from 0x570 on for its Power-on
/// Message. PM Off has no Auto PM Store, which is at 0x1418. The first byte is
/// the key lock, for which only 0 and 1 are written.
#[test]
fn a_profile_is_copied_without_its_message() -> TestResult {
    let mut before = with_different_profiles()?;
    for (profile, lock) in Profile::ALL.into_iter().zip([0, 1].repeat(3)) {
        before.put(0x5_0000 + profile.offset(), &[lock])?;
    }
    let kept: Vec<_> = (0x570..0x580).chain([0x1418]).collect();
    let with_pm_off = kept.as_slice();
    let (_store, always) = kept.split_last().ok_or("nothing is kept")?;
    for (from, to, own) in [
        (Profile::Pm1, Profile::Pm4, always),
        (Profile::PmOff, Profile::Pm3, with_pm_off),
        (Profile::Pm4, Profile::Pm5, always),
        (Profile::Pm5, Profile::PmOff, with_pm_off),
        (Profile::Pm2, Profile::Pm2, always),
    ] {
        let mut after = before.clone();
        after.copy_profile(from, to)?;
        let mut expected = before.clone();
        for region in profile_menu(Profile::PmOff) {
            let source = region.offset_by(from.offset())?;
            expected.put(region.start() + to.offset(), before.bytes(source)?)?;
        }
        for own in own.iter().map(|own| 0x5_0000 + own + to.offset()) {
            expected.put(own, before.stored(own, 1)?)?;
        }
        assert!(after == expected, "{from} to {to}: the bytes");

        let pages = before.replacements(&after)?;
        let (first, last) = (0x5_0000 + to.offset(), 0x5_2000 + to.offset());
        assert!(
            pages
                .iter()
                .all(|page| (first..last).contains(&page.page().address().as_u32())),
            "{from} to {to}: only pages of the copy are written"
        );
        assert_eq!(pages.is_empty(), from == to, "{from} to {to}: any page");
    }
    Ok(())
}

#[test]
fn a_profile_that_was_not_read_is_not_copied() -> TestResult {
    let mut memory = filled(&profile_menu(Profile::Pm1), 1)?;
    let before = memory.clone();
    for (from, to) in [(Profile::Pm1, Profile::Pm2), (Profile::Pm2, Profile::Pm1)] {
        let [missing, ..] = profile_menu(Profile::Pm2);
        assert_eq!(
            memory.copy_profile(from, to),
            Err(NotRead { region: missing }),
            "{from} to {to}"
        );
        assert_eq!(memory, before, "{from} to {to}: nothing is copied");
    }
    memory.copy_profile(Profile::Pm1, Profile::Pm1)?;
    Ok(())
}

#[test]
fn a_reset_profile_has_the_default_of_every_setting() -> TestResult {
    let factory = factory()?;
    for profile in Profile::ALL {
        let mut memory = factory.configuration().clone();
        for region in profile_menu(profile) {
            memory.bytes_mut(region)?.fill(0x31);
        }
        memory.reset_profile(profile)?;
        let settings = Settings::new(memory)?;
        for setting in Setting::ALL
            .iter()
            .copied()
            .filter(|setting| setting.is_per_profile())
        {
            let default = match setting {
                Setting::TimeZone => Some("UTC-05:00"),
                Setting::SpeedDistanceUnits => Some("mi/h, mile"),
                Setting::AltitudeRainUnits => Some("feet, inch"),
                Setting::TemperatureUnit => Some("\u{b0}F"),
                _ => setting.factory_default_in(profile),
            };
            let default = setting.to(default.ok_or("no default")?)?;
            let (held, wanted) = (settings.get_in(setting, profile), default.value());
            // A default is written without a unit where the unit is a setting.
            let same_number = wanted.unit().is_none()
                && wanted.number().is_some()
                && wanted.number() == held.number();
            assert!(
                held == *wanted || same_number,
                "{setting} in {profile}: {held} in place of {wanted}"
            );
        }
    }
    Ok(())
}

#[test]
fn a_reset_changes_one_profile_and_nothing_else() -> TestResult {
    let before = with_different_profiles()?;
    for profile in Profile::ALL {
        let mut after = before.clone();
        after.reset_profile(profile)?;
        let mut expected = before.clone();
        for region in profile_menu(profile) {
            assert_ne!(after.bytes(region)?, before.bytes(region)?, "{profile}");
            expected.put(region.start(), after.bytes(region)?)?;
        }
        assert!(after == expected, "{profile}: only its settings");
        let auto_store = 0x5_1418 + profile.offset();
        let default = [1].as_slice();
        let wanted = match profile {
            // It has no such setting.
            Profile::PmOff => before.stored(auto_store, 1)?,
            _ => default,
        };
        assert_eq!(after.stored(auto_store, 1)?, wanted, "{profile}");

        let vfo = VfoMemory::read(&after, profile)?;
        for (band, megahertz) in [(Band::A, 144), (Band::B, 440)] {
            assert_eq!(vfo.tuning_mode(band), TuningMode::Vfo, "{profile} {band}");
            assert_eq!(
                vfo.in_use(band).receive_frequency.as_hz(),
                megahertz * 1_000_000,
                "{profile} {band}"
            );
            assert_eq!(
                vfo.in_use(band),
                vfo.band(vfo.selected(band)).record(),
                "{profile} {band}: its VFO band"
            );
        }
        for band in VfoBand::ALL {
            let limits = vfo.band(band).limits();
            assert_eq!(
                (limits.lower_mhz(), limits.upper_mhz() + 1),
                band.range_mhz(),
                "{profile}: the whole range of {band:?}"
            );
        }
        let again = after.clone();
        after.reset_profile(profile)?;
        assert!(after == again, "{profile}: a second reset");
    }
    Ok(())
}

#[test]
fn a_profile_is_reset_only_with_all_its_bytes_and_known_defaults() -> TestResult {
    let mut memory = filled(&profile_menu(Profile::Pm1), 1)?;
    let before = memory.clone();
    let [missing, ..] = profile_menu(Profile::Pm2);
    assert_eq!(
        memory.reset_profile(Profile::Pm2),
        Err(ConfigurationError::NotRead(NotRead { region: missing })),
        "a profile that was not read"
    );
    assert_eq!(memory, before, "nothing is changed");
    memory.reset_profile(Profile::Pm1)?;

    let pages: Vec<(Page, Vec<u8>)> = before
        .pages()
        .map(|(page, bytes)| (page, bytes.to_vec()))
        .collect();
    let mut european = Configuration::from_pages(other_identity("1.03", "E,2,1")?, pages)?;
    let before = european.clone();
    let refused = european.reset_profile(Profile::Pm1);
    assert_eq!(
        refused.map_err(|error| error.to_string()),
        Err(
            "the defaults of a radio of type E,2,1 are not known, only those of type K,2,1"
                .to_owned()
        ),
        "another market"
    );
    assert_eq!(european, before, "nothing is changed");
    Ok(())
}

#[test]
fn the_pages_to_write_are_those_with_a_changed_byte() -> TestResult {
    let before = whole(0x11)?;
    assert_eq!(before.replacements(&before)?, [], "nothing changed");
    let mut after = before.clone();
    let addresses = [
        8,
        47,
        56,
        0x4_9300,
        0x4_93FF,
        327_681,
        327_935,
        1_929_215 - 102_400,
    ];
    for address in addresses.into_iter().rev() {
        after.put(address, &[0x22])?;
    }
    let replacements = before.replacements(&after)?;
    assert_eq!(
        replacements
            .iter()
            .map(PageReplacement::page)
            .collect::<Vec<_>>(),
        [
            page(8, 40)?,
            page(56, 200)?,
            page(0x4_9300, 256)?,
            page(327_680, 256)?,
            page(1_826_560, 256)?,
        ],
        "each page once, in address order"
    );
    for replacement in &replacements {
        let region = replacement.page().region();
        assert_eq!(replacement.expected(), before.bytes(region)?, "{region:?}");
        assert_eq!(
            replacement.replacement(),
            after.bytes(region)?,
            "{region:?}"
        );
    }
    Ok(())
}

#[test]
fn a_change_anywhere_in_a_page_is_found() -> TestResult {
    let before = whole(0)?;
    let pages: Vec<Page> = pages_holding(&writable_regions());
    // The marks of the channels come last, and the others by their addresses.
    let marks = Region::new(0x2000, 0x31C8)?;
    let (last, mut expected): (Vec<Page>, Vec<Page>) =
        pages.iter().partition(|page| marks.overlaps(page.region()));
    expected.extend(last);
    for at_the_end in [false, true] {
        let mut after = before.clone();
        for page in &pages {
            let address = if at_the_end {
                page.end() - 1
            } else {
                page.address().as_u32()
            };
            after.put(address, &[1])?;
        }
        let found: Vec<Page> = before
            .replacements(&after)?
            .iter()
            .map(PageReplacement::page)
            .collect();
        assert_eq!(found, expected, "at the end: {at_the_end}");
    }
    Ok(())
}

#[test]
fn what_no_program_writes_is_not_written() -> TestResult {
    let before = whole(0)?;
    for address in [0, 7, 48, 55, 0x2_3300, 546_816, 1_929_471] {
        let mut after = before.clone();
        after.put(address, &[1])?;
        assert_eq!(
            before.replacements(&after),
            Err(ConfigurationError::NotWritable { address }),
            "{address} is in no page that can be written"
        );
    }
    Ok(())
}

/// With another byte in these places the radio starts as a repeater, reports
/// another type or resets its profiles.
#[test]
fn a_byte_that_would_stop_the_radio_is_not_written() -> TestResult {
    let locks = [0x5_0000, 0x5_2000, 0x5_4000, 0x5_6000, 0x5_8000, 0x5_A000];
    for held in [0, 1] {
        let before = whole(held)?;
        for address in [0x4_F002, 0x4_F0F0].into_iter().chain(locks) {
            for value in [0, 1, 2, 0xFF] {
                let mut after = before.clone();
                after.put(address, &[value])?;
                let written = before.replacements(&after);
                if value == held {
                    assert_eq!(written?, [], "{address:#x} stays {held}");
                } else if value < 2 && locks.contains(&address) {
                    assert_eq!(written?.len(), 1, "{address:#x}: a key lock of {value}");
                } else {
                    let refused = Err(ConfigurationError::NotWritable { address });
                    assert_eq!(written, refused, "{address:#x} from {held} to {value}");
                }
            }
        }
    }
    let unknown = whole(0xFF)?;
    let mut mended = unknown.clone();
    for address in locks {
        mended.put(address, &[0])?;
    }
    let pages = unknown.replacements(&mended)?;
    assert_eq!(pages.len(), locks.len(), "an unknown lock can be mended");
    Ok(())
}

/// The radio makes a partial reset for one number in the place of the item of
/// the menu that was selected last.
#[test]
fn a_number_that_resets_the_radio_is_not_written() -> TestResult {
    let sound = whole(0)?;
    for address in [0x5_018C, 0x5_218C, 0x5_418C, 0x5_618C, 0x5_818C, 0x5_A18C] {
        for bytes in [[0xB8, 0], [0xFF, 0], [0, 0xFF]] {
            let mut after = sound.clone();
            after.put(address, &bytes)?;
            let pages = sound.replacements(&after)?;
            assert_eq!(pages.len(), 1, "{address:#x}: {bytes:x?}");
        }
        let mut resets = sound.clone();
        resets.put(address, &[0xFF; 2])?;
        let refused = Err(ConfigurationError::NotWritable { address });
        assert_eq!(sound.replacements(&resets), refused, "{address:#x}");
        let mended = resets.replacements(&sound)?;
        assert_eq!(mended.len(), 1, "{address:#x} can be mended");
    }
    Ok(())
}

#[test]
fn a_page_is_written_only_when_all_of_it_was_read() -> TestResult {
    let before = filled(&[Region::new(8, 28)?], 0)?;
    let mut after = before.clone();
    after.put(10, &[1])?;
    assert_eq!(
        before.replacements(&after),
        Err(ConfigurationError::NotRead(NotRead {
            region: Region::new(8, 48)?
        })),
        "the rest of the page is not known"
    );
    Ok(())
}

#[test]
fn only_configurations_of_the_same_bytes_have_pages_to_write() -> TestResult {
    let less = filled(&[Region::new(8, 48)?], 0)?;
    let more = filled(&[Region::new(8, 48)?, Region::new(56, 256)?], 0)?;
    let missing = Err(ConfigurationError::NotRead(NotRead {
        region: Region::new(56, 256)?,
    }));
    assert_eq!(less.replacements(&more), missing, "what is there now?");
    assert_eq!(more.replacements(&less), missing, "what should be there?");
    Ok(())
}

#[test]
fn pages_that_a_change_relies_on_are_compared_too() -> TestResult {
    let before = whole(0)?;
    let mut after = before.clone();
    after.put(300, &[1])?;
    let guarded = before.guarded_replacements(
        &after,
        [page(0x1_0000, 256)?, page(256, 160)?, page(8, 40)?],
    )?;
    assert_eq!(
        guarded
            .iter()
            .map(|replacement| {
                (
                    replacement.page(),
                    replacement.expected() != replacement.replacement(),
                )
            })
            .collect::<Vec<_>>(),
        [
            (page(8, 40)?, false),
            (page(256, 160)?, true),
            (page(0x1_0000, 256)?, false),
        ],
        "each page once, in address order, changed or not"
    );
    for guard in [page(8, 39)?, page(0, 8)?, page(256, 1)?] {
        assert_eq!(
            before.guarded_replacements(&after, [guard]),
            Err(ConfigurationError::NotWritable {
                address: guard.address().as_u32()
            }),
            "a guard must cover a canonical writable page"
        );
    }
    Ok(())
}

#[test]
fn a_comparison_names_every_changed_byte() -> TestResult {
    let before = standard(0x11)?;
    let same = before.diff(&before)?;
    assert_eq!(same.compared_pages(), 1_138, "the pages of a backup");
    assert_eq!(same.compared_bytes(), 289_968, "the bytes of a backup");
    assert_eq!(same.changed_bytes(), 0, "nothing changed");
    assert_eq!(same.pages(), [], "nor did a page");

    let mut after = before.clone();
    let addresses = [8, 47, 56, 327_680, 327_935, 376_319];
    for address in addresses.into_iter().rev() {
        after.put(address, &[0x22])?;
    }
    for (earlier, later, old, new) in [(&before, &after, 0x11, 0x22), (&after, &before, 0x22, 0x11)]
    {
        let diff = earlier.diff(later)?;
        assert_eq!(diff.compared_bytes(), 289_968, "all bytes are compared");
        assert_eq!(diff.changed_bytes(), addresses.len(), "six bytes differ");
        assert_eq!(diff.pages().len(), 4, "in four pages");
        let changes: Vec<ChangedByte> = diff
            .pages()
            .iter()
            .flat_map(ChangedPage::changes)
            .copied()
            .collect();
        assert_eq!(
            changes
                .iter()
                .map(|change| change.address().as_u32())
                .collect::<Vec<_>>(),
            addresses,
            "in address order"
        );
        for change in changes {
            assert_eq!((change.before(), change.after()), (old, new), "{change:?}");
        }
        for changed in diff.pages() {
            let region = changed.page().region();
            assert!(
                changed
                    .changes()
                    .iter()
                    .all(|change| region.contains(change.address())),
                "{region:?} holds its changes"
            );
        }
    }
    Ok(())
}

#[test]
fn a_comparison_looks_at_the_first_and_the_last_byte_of_each_page() -> TestResult {
    let diff = standard(0)?.diff(&standard(255)?)?;
    assert_eq!(diff.pages().len(), 1_138, "every page changed");
    assert_eq!(diff.changed_bytes(), 289_968, "every byte changed");
    for changed in diff.pages() {
        let addresses = || changed.changes().iter().map(|change| change.address());
        assert_eq!(addresses().count(), changed.page().len(), "{changed:?}");
        assert_eq!(
            addresses().next(),
            Some(changed.page().address()),
            "the first byte"
        );
        assert_eq!(
            addresses().next_back().map(Address::as_u32),
            Some(changed.page().end() - 1),
            "the last byte"
        );
    }
    Ok(())
}

#[test]
fn only_whole_backups_are_compared() -> TestResult {
    let whole = standard(0)?;
    let pages: Vec<Page> = menu_regions().into_iter().flat_map(Region::pages).collect();
    for missing in [0, 500, 1_137] {
        let missing = *pages.get(missing).ok_or("a page of a backup")?;
        let rest = pages.iter().filter(|page| **page != missing);
        let part =
            Configuration::from_pages(identity()?, rest.map(|page| (*page, vec![0; page.len()])))?;
        assert!(!part.is_standard(), "without {missing:?}");
        let region = missing.region();
        for result in [whole.diff(&part), part.diff(&whole)] {
            assert_eq!(
                result,
                Err(ConfigurationError::NotRead(NotRead { region })),
                "the page is missing on one side"
            );
        }
    }
    Ok(())
}

#[test]
fn a_comparison_takes_any_firmware_but_only_one() -> TestResult {
    let with = |identity: Identity| {
        let pages = menu_regions().into_iter().flat_map(Region::pages);
        Configuration::from_pages(identity, pages.map(|page| (page, vec![0; page.len()])))
    };
    let unknown = with(other_identity("9.99", "UNKNOWN")?)?;
    assert_eq!(
        unknown.diff(&unknown)?.changed_bytes(),
        0,
        "a comparison needs no known firmware"
    );
    let before = with(identity()?)?;
    for (firmware, radio_type) in [
        ("1.03", "K,2,1"),
        ("01.02", "K,2,1"),
        ("1.02", "J,2,1"),
        ("1.02", "K,2,2"),
    ] {
        let other = other_identity(firmware, radio_type)?;
        let after = with(other.clone())?;
        let mismatch = ConfigurationError::IdentityMismatch {
            before: identity()?,
            after: other,
        };
        assert_eq!(before.diff(&after), Err(mismatch.clone()), "a comparison");
        assert_eq!(before.replacements(&after), Err(mismatch), "pages to write");
    }
    Ok(())
}

#[test]
fn a_comparison_with_a_file_needs_the_same_type_only() -> TestResult {
    let read = standard(0)?;
    let file = |radio_type: &str| {
        let header = D750Header::new(D750Layout::Program, &other_identity("1.02", radio_type)?)?;
        let image = vec![0; D750Layout::Program.image_size()];
        let file = Configuration::from_d750(&D750File::new(header, image)?)?;
        Ok::<_, Box<dyn std::error::Error>>(file)
    };
    let saved = file("K,2,1")?;
    assert_eq!(
        saved.identity().firmware.as_str(),
        "1.00",
        "the version of the program"
    );
    assert_eq!(read.diff(&saved)?.changed_bytes(), 0, "from the radio on");
    assert_eq!(saved.diff(&read)?.changed_bytes(), 0, "from the file on");
    let refused = read.diff(&file("E,2,1")?);
    assert!(
        matches!(refused, Err(ConfigurationError::IdentityMismatch { .. })),
        "{refused:?}"
    );
    Ok(())
}

#[test]
fn the_debug_form_shows_no_byte() -> TestResult {
    let shown = format!("{:?}", filled(&[Region::new(8, 48)?], 0xAB)?);
    assert!(shown.contains("1.02"), "the radio: {shown}");
    assert!(shown.contains("start: 8"), "the regions: {shown}");
    assert!(
        !shown.contains("171") && !shown.to_lowercase().contains("ab"),
        "a byte of the memory: {shown}"
    );
    Ok(())
}
