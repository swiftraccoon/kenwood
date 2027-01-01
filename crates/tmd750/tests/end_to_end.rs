//! Identify the radio, read the settings of a profile, decode one, change
//! another, write its page and end the session, over the mock transport.

use ax25_codec as _;
use checked_newtype as _;
use dstar_gateway_core as _;
use dstar_station as _;
use durable_file as _;
use encoding_rs as _;
use kenwood_card as _;
use kiss_link as _;
use kiss_tnc as _;
use mcp_d75_extract as _;
use mmdvm as _;
use nmea_codec as _;
use proptest as _;
use thiserror as _;
use tokio_serial as _;
use tracing as _;

use kenwood_schema::{DecodedFieldValue, FieldValue};
use kenwood_tmd750::memory::menu_field;
use kenwood_tmd750::protocol::mcp::regions::{GLOBAL_SETTINGS, profile_menu};
use kenwood_tmd750::protocol::mcp::{ACK, ENTER, EXIT, Header};
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::types::{Page, Region};
use kenwood_tmd750::{Profile, Radio};
use kenwood_transport::MockTransport;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn script_read(mock: &mut MockTransport, page: Page, bytes: &[u8]) {
    let mut reply = Header::write_request(page).to_vec();
    reply.extend_from_slice(bytes);
    mock.expect(&Header::read_request(page), &reply);
    mock.expect(&[ACK], &[ACK]);
}

/// The bytes of `page` in a memory that is zero but for `parts`.
fn stored(page: Page, parts: &[(u32, &[u8])]) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut bytes = vec![0; page.len()];
    for (address, part) in parts {
        if (page.address().as_u32()..page.end()).contains(address) {
            let start = usize::try_from(address - page.address().as_u32())?;
            bytes
                .get_mut(start..start + part.len())
                .ok_or("a part inside its page")?
                .copy_from_slice(part);
        }
    }
    Ok(bytes)
}

#[tokio::test]
async fn a_changed_pm_name_is_one_written_page() -> TestResult {
    let pm_name = menu_field("pm.PmName1").ok_or("pm.PmName1 missing")?;
    let meter = menu_field("radio.MeterType").ok_or("radio.MeterType missing")?;
    let name = pm_name.descriptor.address(None)?.as_u32();
    let meter_type = meter.descriptor.address(Some(Profile::Pm1))?.as_u32();
    let before: [(u32, &[u8]); 2] = [(name, b"HOME"), (meter_type, &[1])];
    let after: [(u32, &[u8]); 2] = [(name, b"MOBILE"), (meter_type, &[1])];

    let mut regions: Vec<Region> = GLOBAL_SETTINGS.to_vec();
    regions.extend(profile_menu(Profile::Pm1));
    let pages: Vec<Page> = regions.iter().copied().flat_map(Region::pages).collect();
    let changed = *pages
        .iter()
        .find(|page| (page.address().as_u32()..page.end()).contains(&name))
        .ok_or("the page of the name")?;
    let mut mock = MockTransport::new();
    mock.expect(b"ID\r", b"ID TM-D750\r");
    mock.expect(b"FV\r", b"FV 1.02\r");
    mock.expect(b"TY\r", b"TY K,2,1\r");
    mock.expect(b"SQ 0\r", b"SQ 0,7\r");
    mock.expect(b"SQ 0,7\r", b"SQ 0,7\r");
    mock.expect(ENTER, b"0M\r");
    for page in &pages {
        script_read(&mut mock, *page, &stored(*page, &before)?);
    }
    script_read(&mut mock, changed, &stored(changed, &before)?);
    let (old, new) = (stored(changed, &before)?, stored(changed, &after)?);
    for request in PageReplacement::new(changed, &old, &new)?.requests() {
        mock.expect(request, &[ACK]);
    }
    script_read(&mut mock, changed, &new);
    mock.expect(&[EXIT], &[ACK]);

    let mut radio = Radio::new(mock);
    let identity = radio.identify().await?;
    assert!(
        identity.is_write_target(),
        "the scripted radio is a write target"
    );
    let mut session = radio.enter_mcp().await?;
    let read = session.read_regions(&regions, |_| async {}).await?;
    assert_eq!(read.identity(), &identity);
    assert_eq!(
        read.field(&pm_name.descriptor, None)?,
        DecodedFieldValue::Text("HOME".to_owned())
    );
    assert_eq!(
        read.field(&meter.descriptor, Some(Profile::Pm1))?,
        DecodedFieldValue::Unsigned(1)
    );
    let mut wanted = read.clone();
    wanted.set_field(&pm_name.descriptor, None, FieldValue::Text("MOBILE"))?;
    let report = session
        .compare_exchange_pages(
            &read.replacements(&wanted)?,
            |_| async { Ok(()) },
            |_| async {},
        )
        .await?;
    assert_eq!(report.verified_pages, [changed]);
    session.exit().await?;
    radio.into_transport().assert_complete();
    Ok(())
}
