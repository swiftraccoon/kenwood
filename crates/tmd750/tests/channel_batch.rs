//! Batch memory-channel programming over scripted transports: CAT stores and
//! clears, then channel names in one MCP session.

use ax25_codec as _;
use checked_newtype as _;
use dstar_gateway_core as _;
use dstar_station as _;
use durable_file as _;
use encoding_rs as _;
use kenwood_card as _;
use kenwood_schema as _;
use kiss_link as _;
use kiss_tnc as _;
use mcp_d75_extract as _;
use mmdvm as _;
use nmea_codec as _;
use proptest as _;
use thiserror as _;
use tokio_serial as _;
use tracing as _;

use kenwood_tmd750::error::{CommandName, ProtocolError};
use kenwood_tmd750::protocol::mcp::{ACK, Header};
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::radio::{ChannelBatchError, ChannelWrite, Progress};
use kenwood_tmd750::types::{Address, CatMemoryChannelRecord, MemoryChannelAddress, Page};
use kenwood_tmd750::{Band, Channels, Error, Radio};
use kenwood_transport::MockTransport;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const VFO: &str = "0145190000,0000600000,2,2,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00";
const STORED_995: &str = "995,0145190000,0000600000,2,2,0,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00,0";
const STORED_996: &str = "996,0145190000,0000600000,2,2,0,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00,0";

fn scripted_identity(mock: &mut MockTransport, firmware: &str) {
    mock.expect(b"ID\r", b"ID TM-D750\r");
    mock.expect(b"FV\r", format!("FV {firmware}\r").as_bytes());
    mock.expect(b"TY\r", b"TY K,2,1\r");
}

/// Before each change of a channel, both bands are asked for theirs.
fn scripted_vfo_mode(mock: &mut MockTransport) {
    mock.expect(b"VM 0\r", b"VM 0,0\r");
    mock.expect(b"VM 1\r", b"VM 1,0\r");
}

/// An `ID` finds out whether this was the only answer to `line`.
fn scripted_refusal(mock: &mut MockTransport, line: &str) {
    mock.expect(format!("{line}\r").as_bytes(), b"N\r");
    mock.expect(b"ID\r", b"ID TM-D750\r");
}

/// A channel record taken from a scripted `FO 0` read.
async fn record(radio: &mut Radio<MockTransport>) -> Result<CatMemoryChannelRecord, Error> {
    Ok(CatMemoryChannelRecord::from_channel(
        radio.get_channel_record(Band::A).await?,
        false,
    ))
}

fn page(address: u32) -> Result<Page, Box<dyn std::error::Error>> {
    Ok(Page::new(Address::new(address)?, 256)?)
}

fn read(mock: &mut MockTransport, page: Page, data: &[u8]) {
    let mut reply = Header::write_request(page).to_vec();
    reply.extend_from_slice(data);
    mock.expect(&Header::read_request(page), &reply);
    mock.expect(&[ACK], &[ACK]);
}

#[tokio::test(start_paused = true)]
async fn a_batch_stores_and_clears_each_channel_in_order() -> TestResult {
    let mut mock = MockTransport::new();
    mock.expect(b"FO 0\r", format!("FO 0,{VFO}\r").as_bytes());
    scripted_identity(&mut mock, "1.02");
    scripted_vfo_mode(&mut mock);
    mock.expect(
        format!("ME {STORED_995}\r").as_bytes(),
        format!("ME {STORED_995}\r").as_bytes(),
    );
    mock.expect(b"ME 995\r", format!("ME {STORED_995}\r").as_bytes());
    // A channel is cleared while nobody tunes the radio.
    for _ in 0..2 {
        mock.expect(b"BC\r", b"BC 0,0\r");
        mock.expect(b"FQ 0\r", b"FQ 0,0145190000\r");
    }
    scripted_vfo_mode(&mut mock);
    mock.expect(b"BC\r", b"BC 0,0\r");
    mock.expect(b"FQ 0\r", b"FQ 0,0145190000\r");
    mock.expect(b"ME 996,\r", b"ME 996\r");
    scripted_refusal(&mut mock, "ME 996");
    let mut radio = Radio::new(mock);
    let stored = record(&mut radio).await?;
    let first = MemoryChannelAddress::regular(995)?;
    let second = MemoryChannelAddress::regular(996)?;

    let mut seen = Vec::new();
    let programmed = radio
        .program_memory_channels(
            &[
                (first, ChannelWrite::Store(stored.clone())),
                (second, ChannelWrite::Clear),
            ],
            |progress| seen.push(progress),
        )
        .await?;
    assert_eq!(programmed, [(first, Some(stored)), (second, None)]);
    assert_eq!(
        seen,
        [
            Progress { done: 1, total: 2 },
            Progress { done: 2, total: 2 }
        ]
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn a_batch_stops_at_its_first_failure_and_reports_what_finished() -> TestResult {
    let mut mock = MockTransport::new();
    mock.expect(b"FO 0\r", format!("FO 0,{VFO}\r").as_bytes());
    scripted_identity(&mut mock, "1.02");
    scripted_vfo_mode(&mut mock);
    mock.expect(
        format!("ME {STORED_995}\r").as_bytes(),
        format!("ME {STORED_995}\r").as_bytes(),
    );
    mock.expect(b"ME 995\r", format!("ME {STORED_995}\r").as_bytes());
    // The first one can be for a scan, which it ends.
    for _ in 0..2 {
        scripted_vfo_mode(&mut mock);
        scripted_refusal(&mut mock, &format!("ME {STORED_996}"));
    }
    let mut radio = Radio::new(mock);
    let stored = record(&mut radio).await?;
    let first = MemoryChannelAddress::regular(995)?;
    let second = MemoryChannelAddress::regular(996)?;
    let third = MemoryChannelAddress::regular(997)?;

    let result = radio
        .program_memory_channels(
            &[
                (first, ChannelWrite::Store(stored.clone())),
                (second, ChannelWrite::Store(stored.clone())),
                (third, ChannelWrite::Clear),
            ],
            |_| {},
        )
        .await;
    let Err(ChannelBatchError {
        completed,
        failed,
        source,
    }) = result
    else {
        return Err(format!("the rejected write must stop the batch: {result:?}").into());
    };
    assert_eq!(completed, [(first, Some(stored))]);
    assert_eq!(failed, second);
    assert!(
        matches!(
            source.as_ref(),
            Error::Protocol(ProtocolError::NotAvailable {
                command: CommandName::Me
            })
        ),
        "{source:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

/// The pages of the three tables with the channels.
fn table_pages() -> Result<Vec<Page>, Box<dyn std::error::Error>> {
    let mut pages = Vec::new();
    for region in Channels::regions() {
        for start in (region.start()..region.end()).step_by(256) {
            pages.push(page(start)?);
        }
    }
    Ok(pages)
}

#[tokio::test]
async fn channel_names_are_read_changed_and_written_in_one_session() -> TestResult {
    let names_page = page(0x1_0000)?;
    let before = [0_u8; 256];
    let mut after = before;
    after
        .get_mut(..10)
        .ok_or("the first name")?
        .copy_from_slice(b"Repeater 1");
    let mut mock = MockTransport::new();
    scripted_identity(&mut mock, "1.02");
    mock.expect(b"SQ 0\r", b"SQ 0,7\r");
    mock.expect(b"SQ 0,7\r", b"SQ 0,7\r");
    mock.expect(b"0M PROGRAM\r", b"0M\r");
    for page in table_pages()? {
        read(&mut mock, page, &before);
    }
    read(&mut mock, names_page, &before);
    for request in PageReplacement::new(names_page, &before, &after)?.requests() {
        mock.expect(request, &[ACK]);
    }
    read(&mut mock, names_page, &after);
    mock.expect(b"E", &[ACK]);

    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    let memory = session
        .read_regions(&Channels::regions(), |_| async {})
        .await?;
    let mut channels = Channels::read(&memory)?;
    channels.set_name(MemoryChannelAddress::regular(0)?, "Repeater 1".parse()?);
    let mut changed = memory.clone();
    channels.store(&mut changed)?;
    let mut intents = 0;
    let report = session
        .compare_exchange_pages(
            &memory.replacements(&changed)?,
            |_| {
                intents += 1;
                async { Ok(()) }
            },
            |_| async {},
        )
        .await?;
    assert_eq!(report.verified_pages, [names_page]);
    assert_eq!(intents, 1);
    session.exit().await?;
    radio.into_transport().assert_complete();
    Ok(())
}
