//! Reads and writes menu settings by their name.
//!
//! | Task | Method |
//! | --- | --- |
//! | Read settings | [`Radio::read_menu_snapshot`] |
//! | Change them if nothing else has changed them since | [`Radio::compare_exchange_menu_patches`] |
//! | Set them, whatever they are now | [`Radio::apply_menu_patches_via_mcp`] |
//!
//! [`menu_field`](crate::memory::menu_field) finds a setting by its name, and
//! [`PatchPlanner`](crate::memory::PatchPlanner) checks and collects the new
//! values. Each method runs one session of [programming
//! mode](super::programming#programming-mode), however many settings it gets.
//!
//! ```rust,no_run
//! use kenwood_schema::FieldValue;
//! use kenwood_thd75::memory::{PatchPlanner, menu_field};
//! use kenwood_thd75::{Radio, SerialTransport};
//!
//! async fn beep_off(radio: &mut Radio<SerialTransport>) -> Result<(), Box<dyn std::error::Error>> {
//!     let beep = menu_field("radio.Beep").ok_or("unknown setting")?;
//!     let now = radio.read_menu_snapshot(&[beep]).await?;
//!     println!("{:?}", now.value(beep)?);
//!
//!     let mut plan = PatchPlanner::new();
//!     beep.plan_value(&mut plan, FieldValue::Bool(false))?;
//!     radio.compare_exchange_menu_patches(&plan.finish()?, &now).await?;
//!     Ok(())
//! }
//! ```

use crate::error::Error;
use crate::memory::menu_fields::MenuField;
use crate::memory::schema::SchemaError;
use crate::memory::{
    MCP_D75_SCHEMA_FIRMWARE, MCP_D75_SCHEMA_FIRMWARE_IDENTITIES, MCP_D75_SCHEMA_MODEL, PatchSet,
    is_supported_mcp_d75_schema_target,
};
use crate::protocol::programming::{self, McpPage, WritableMcpPage};
use crate::types::SerialInformation;
use kenwood_schema::{DecodedFieldValue, ValueDomain};
use kenwood_transport::Transport;

use super::programming::McpPageExchange;
use super::{Radio, mcp_offsets};

/// The memory pages that hold some menu settings.
///
/// [`Radio::read_menu_snapshot`] reads them from the radio, and
/// [`MemoryImage::menu_snapshot`](crate::MemoryImage::menu_snapshot) takes them
/// from a backup.
///
/// A snapshot that was read from a radio keeps its serial number, and
/// [`Radio::compare_exchange_menu_patches`] refuses any other TH-D75.
#[derive(Debug)]
pub struct MenuFieldSnapshot {
    /// The radio that the pages were read from, if they are from one.
    radio: Option<SerialInformation>,
    /// In ascending order, each page once.
    pages: Vec<(McpPage, [u8; programming::PAGE_SIZE])>,
}

impl MenuFieldSnapshot {
    /// Makes a snapshot of pages that you have already.
    ///
    /// The pages do not say from which radio they are. If you write such a
    /// snapshot, compare the [serial number](Radio::get_serial_information)
    /// yourself first.
    ///
    /// # Errors
    ///
    /// Returns [`Error::McpSnapshotDuplicatePage`] if a page occurs twice.
    pub fn from_pages(
        mut pages: Vec<(McpPage, [u8; programming::PAGE_SIZE])>,
    ) -> Result<Self, Error> {
        pages.sort_unstable_by_key(|(page, _)| *page);
        for [(page, _), (next, _)] in pages.array_windows() {
            if page == next {
                return Err(Error::McpSnapshotDuplicatePage { page: *page });
            }
        }
        Ok(Self { radio: None, pages })
    }

    /// Returns the value of a setting.
    ///
    /// # Errors
    ///
    /// Returns [`SchemaError::SnapshotPageMissing`] if the snapshot does not hold
    /// the setting, and other errors for stored bytes that are no value of the
    /// menu. Use [`stored_value`](Self::stored_value) to read those.
    pub fn value(&self, field: &MenuField) -> Result<DecodedFieldValue, SchemaError> {
        self.decode(field, ValueDomain::Writable)
    }

    /// Returns the value of a setting, also a number that the menu does not offer.
    ///
    /// # Errors
    ///
    /// Returns [`SchemaError::SnapshotPageMissing`] if the snapshot does not hold
    /// the setting, and other errors for stored bytes that are not of the type of
    /// the setting.
    pub fn stored_value(&self, field: &MenuField) -> Result<DecodedFieldValue, SchemaError> {
        self.decode(field, ValueDomain::Stored)
    }

    fn decode(
        &self,
        field: &MenuField,
        domain: ValueDomain,
    ) -> Result<DecodedFieldValue, SchemaError> {
        let descriptor = field.descriptor;
        let mut start = descriptor.offset % programming::PAGE_SIZE;
        let len = descriptor.codec.encoded_len();
        let mut bytes = Vec::new();
        for page in descriptor.pages()? {
            let data = self.page(page).ok_or(SchemaError::SnapshotPageMissing {
                field: descriptor.name,
                page,
            })?;
            let count = (len - bytes.len()).min(programming::PAGE_SIZE - start);
            let part = data
                .get(start..start + count)
                .unwrap_or_else(|| unreachable!("field fragment fits its page"));
            if count == len {
                return descriptor.decode_bytes(part, domain);
            }
            bytes.extend_from_slice(part);
            start = 0;
        }
        descriptor.decode_bytes(&bytes, domain)
    }

    /// Returns the pages in ascending order.
    #[must_use]
    pub fn pages(&self) -> &[(McpPage, [u8; programming::PAGE_SIZE])] {
        &self.pages
    }

    /// Returns one page, or `None` if the snapshot does not hold it.
    #[must_use]
    pub fn page(&self, page: McpPage) -> Option<&[u8; programming::PAGE_SIZE]> {
        let index = self
            .pages
            .binary_search_by_key(&page, |(read, _)| *read)
            .ok()?;
        self.pages.get(index).map(|(_, data)| data)
    }
}

fn menu_pages(fields: &[&MenuField]) -> Result<Vec<McpPage>, SchemaError> {
    let mut pages = Vec::new();
    for field in fields {
        pages.extend(field.descriptor.pages()?);
    }
    pages.sort_unstable();
    pages.dedup();
    Ok(pages)
}

impl crate::MemoryImage {
    /// Copies the pages that hold some menu settings.
    ///
    /// Later changes of the image do not change the copy. Use it to see what a
    /// [`MenuRestore`](crate::memory::backup::MenuRestore) would change, without a
    /// radio.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Schema`] if a setting lies outside the image.
    pub fn menu_snapshot(&self, fields: &[&MenuField]) -> Result<MenuFieldSnapshot, Error> {
        let (data, _) = self.as_raw().as_chunks::<{ programming::PAGE_SIZE }>();
        let mut pages = Vec::new();
        for page in menu_pages(fields)? {
            let bytes = data
                .get(usize::from(page.as_raw()))
                .unwrap_or_else(|| unreachable!("validated page in a complete memory image"));
            pages.push((page, *bytes));
        }
        Ok(MenuFieldSnapshot { radio: None, pages })
    }
}

impl<T: Transport> Radio<T> {
    fn check_menu_bluetooth(&self, patches: &PatchSet) -> Result<(), Error> {
        let page = WritableMcpPage::new(mcp_offsets::page(mcp_offsets::BLUETOOTH))?;
        let index = mcp_offsets::byte_index(mcp_offsets::BLUETOOTH);
        if self.transport.uses_bluetooth()
            && let Some(patch) = patches.page(page)
            && patch
                .bytes()
                .iter()
                .any(|byte| byte.offset() == index && byte.apply(1) != 1)
        {
            return Err(Error::BluetoothControlActive);
        }
        Ok(())
    }

    /// Writes menu settings and returns the pages that were written.
    ///
    /// Reads the pages, changes only the bits of these settings and writes each
    /// page that is then different. An empty set sends nothing to the radio.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](super::programming#errors-of-a-session).
    /// Pages that were written before an error keep their new settings. These
    /// errors come before programming mode:
    ///
    /// - [`Error::BluetoothControlActive`] if a setting would switch Bluetooth off
    ///   while it is the connection.
    /// - [`Error::McpUnsupportedSchemaTarget`] from
    ///   [`Self::verify_mcp_schema_target`].
    /// - [`Error::RadioIdentityMismatch`] if this [`Radio`] has read another
    ///   serial number before.
    pub async fn apply_menu_patches_via_mcp(
        &mut self,
        patches: &PatchSet,
    ) -> Result<Vec<WritableMcpPage>, Error> {
        let pages: Vec<WritableMcpPage> = patches.pages().collect();
        if pages.is_empty() {
            return Ok(Vec::new());
        }

        self.check_menu_bluetooth(patches)?;
        let _radio = self.verify_mcp_radio().await?;
        self.modify_memory_pages(&pages, |page, data| {
            if let Some(page_patch) = patches.page(page) {
                page_patch.apply_to_page(data);
            }
        })
        .await
    }

    /// Reads menu settings.
    ///
    /// An empty list sends nothing to the radio.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](super::programming#errors-of-a-session).
    /// These errors come before programming mode:
    ///
    /// - [`Error::Schema`] if a setting lies outside the memory of the radio.
    /// - [`Error::McpUnsupportedSchemaTarget`] from
    ///   [`Self::verify_mcp_schema_target`].
    /// - [`Error::RadioIdentityMismatch`] if this [`Radio`] has read another
    ///   serial number before.
    pub async fn read_menu_snapshot(
        &mut self,
        fields: &[&MenuField],
    ) -> Result<MenuFieldSnapshot, Error> {
        if fields.is_empty() {
            return MenuFieldSnapshot::from_pages(Vec::new());
        }

        let span = menu_pages(fields)?;
        let radio = self.verify_mcp_radio().await?;
        let pages = self.read_sparse_memory_pages(&span).await?;
        Ok(MenuFieldSnapshot {
            radio: Some(radio),
            ..MenuFieldSnapshot::from_pages(pages)?
        })
    }

    /// Writes menu settings if the radio still has the pages of `snapshot`, and
    /// returns the pages that were written.
    ///
    /// Reads the pages again first. If one of them is different, even in another
    /// setting, nothing is written. An empty set sends nothing to the radio.
    ///
    /// # Errors
    ///
    /// - [`Error::McpPageExchange`] with
    ///   [`McpPageExchangeError`](super::programming::McpPageExchangeError): a page
    ///   was different, or the session failed. It names the pages that may have
    ///   changed.
    /// - [`Error::McpSnapshotPageMissing`] if `snapshot` lacks a page that is to be
    ///   written. Nothing was written.
    /// - [`Error::RadioIdentityMismatch`] if `snapshot` was read from another
    ///   radio, or this [`Radio`] has read another serial number before. Nothing
    ///   was written.
    /// - [`Error::BluetoothControlActive`] and
    ///   [`Error::McpUnsupportedSchemaTarget`] as in
    ///   [`Self::apply_menu_patches_via_mcp`].
    pub async fn compare_exchange_menu_patches(
        &mut self,
        patches: &PatchSet,
        snapshot: &MenuFieldSnapshot,
    ) -> Result<Vec<WritableMcpPage>, Error> {
        let pages: Vec<WritableMcpPage> = patches.pages().collect();
        if pages.is_empty() {
            return Ok(Vec::new());
        }

        self.check_menu_bluetooth(patches)?;
        let radio = self.verify_mcp_radio().await?;
        if let Some(expected) = &snapshot.radio
            && *expected != radio
        {
            return Err(Error::RadioIdentityMismatch {
                expected: Box::new(expected.clone()),
                actual: Box::new(radio),
            });
        }

        let mut exchanges = Vec::with_capacity(pages.len());
        for page in pages {
            let expected = snapshot
                .page(page.page())
                .ok_or(Error::McpSnapshotPageMissing { page })?;
            let mut replacement = *expected;
            if let Some(page_patch) = patches.page(page) {
                page_patch.apply_to_page(&mut replacement);
            }
            exchanges.push(McpPageExchange::new(page, *expected, replacement));
        }
        let written = self.compare_exchange_memory_pages(&exchanges).await?;
        Ok(written)
    }

    /// Checks that the names and places of the menu settings fit the connected
    /// radio (`ID`, `FV`).
    ///
    /// They fit a TH-D75 with firmware 1.03, which reports its version as `1.03`,
    /// `1.03.000` or `1.03.AZM`. The methods for menu settings check this
    /// themselves.
    ///
    /// # Errors
    ///
    /// Returns [`Error::McpUnsupportedSchemaTarget`] for another model or firmware,
    /// and the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn verify_mcp_schema_target(&mut self) -> Result<(), Error> {
        let identity = self.identify().await?;
        let firmware = self.get_firmware_version().await?;
        if is_supported_mcp_d75_schema_target(identity.model, &firmware) {
            Ok(())
        } else {
            Err(Error::McpUnsupportedSchemaTarget {
                expected_model: MCP_D75_SCHEMA_MODEL,
                expected_firmware: MCP_D75_SCHEMA_FIRMWARE,
                accepted_firmware_identities: MCP_D75_SCHEMA_FIRMWARE_IDENTITIES,
                actual_model: identity.model,
                actual_firmware: firmware,
            })
        }
    }

    /// Checks model and firmware and reads the serial number.
    ///
    /// This handle keeps the first serial number that it reads. It compares each
    /// later one with it, also after every new connection, and refuses another
    /// radio with [`Error::RadioIdentityMismatch`].
    pub(crate) async fn verify_mcp_radio(&mut self) -> Result<SerialInformation, Error> {
        self.verify_mcp_schema_target().await?;
        self.get_serial_information().await
    }

    /// Like [`Self::verify_mcp_schema_target`], but sends nothing if a supported
    /// model and firmware were read on this connection already.
    pub(super) async fn require_mcp_schema_target(&mut self) -> Result<(), Error> {
        match (self.model, &self.firmware_version) {
            (Some(model), Some(firmware))
                if is_supported_mcp_d75_schema_target(model, firmware) =>
            {
                Ok(())
            }
            _ => self.verify_mcp_schema_target().await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::MenuFieldSnapshot;
    use crate::error::Error;
    use crate::memory::PatchPlanner;
    use crate::memory::menu_fields::menu_field;
    use crate::memory::schema::SchemaError;
    use crate::protocol::programming;
    use crate::radio::Radio;
    use kenwood_schema::{DecodedFieldValue, FieldValue};
    use kenwood_transport::MockTransport;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn offline_snapshot_owns_only_selected_complete_pages() -> TestResult {
        let beep = menu_field("radio.Beep").ok_or("missing beep field")?;
        let volume = menu_field("radio.BeepVolume").ok_or("missing volume field")?;
        let bitmap = menu_field("radio.PoweronBitmap").ok_or("missing bitmap")?;
        let data = include_bytes!("../../tests/fixtures/memory_dump.bin");
        let mut image = crate::MemoryImage::from_raw(data.to_vec())?;
        assert!(
            image.menu_snapshot(&[])?.pages().is_empty(),
            "empty selection"
        );
        let snapshot = image.menu_snapshot(&[bitmap, beep, volume, beep])?;
        image.as_raw_mut().fill(0);
        assert_eq!(snapshot.pages().len(), bitmap.descriptor.pages()?.len() + 1);
        let first = snapshot.pages().first().ok_or("missing page")?;
        assert_eq!(first.0, programming::McpPage::new(0x10)?);
        assert_eq!(Some(first.1.as_slice()), data.get(0x1000..0x1100));
        assert_eq!(snapshot.stored_value(bitmap)?, bitmap.read_stored(data)?);
        Ok(())
    }

    #[test]
    fn sparse_decode_matches_full_image_for_every_catalog_field() -> TestResult {
        let image = include_bytes!("../../tests/fixtures/memory_dump.bin");
        let mut pages = Vec::new();
        for (index, page) in image
            .as_chunks::<{ programming::PAGE_SIZE }>()
            .0
            .iter()
            .enumerate()
        {
            pages.push((programming::McpPage::new(u16::try_from(index)?)?, *page));
        }
        let snapshot = MenuFieldSnapshot::from_pages(pages)?;
        for field in crate::memory::MCP_D75_MENU_FIELDS {
            assert_eq!(
                snapshot.value(field),
                field.read(image),
                "{}",
                field.descriptor.name
            );
            assert_eq!(
                snapshot.stored_value(field),
                field.read_stored(image),
                "{}",
                field.descriptor.name
            );
        }
        Ok(())
    }

    #[test]
    fn snapshot_page_order_and_uniqueness() -> TestResult {
        let first = programming::McpPage::new(0x10)?;
        let second = programming::McpPage::new(0x11)?;
        let on = [1; programming::PAGE_SIZE];
        let off = [0; programming::PAGE_SIZE];
        let duplicate =
            MenuFieldSnapshot::from_pages(vec![(first, on), (second, on), (first, off)]);
        assert!(
            matches!(duplicate, Err(Error::McpSnapshotDuplicatePage { page }) if page == first),
            "{duplicate:?}"
        );
        let snapshot = MenuFieldSnapshot::from_pages(vec![(second, off), (first, on)])?;
        assert_eq!(snapshot.pages(), &[(first, on), (second, off)]);
        Ok(())
    }

    #[tokio::test]
    async fn bluetooth_shutdown_is_refused_before_batch_io() -> TestResult {
        use crate::radio::tests::BluetoothMock;
        let bluetooth = menu_field("radio.BluetoothOnOff").ok_or("missing Bluetooth field")?;
        let mut planner = PatchPlanner::new();
        bluetooth.plan_value(&mut planner, FieldValue::Bool(false))?;
        let patches = planner.finish()?;
        let page = bluetooth.descriptor.page()?;
        let snapshot = MenuFieldSnapshot::from_pages(vec![(page, [1; programming::PAGE_SIZE])])?;
        let mut radio = Radio::new(BluetoothMock(MockTransport::new()));
        let direct = radio.apply_menu_patches_via_mcp(&patches).await;
        let guarded = radio
            .compare_exchange_menu_patches(&patches, &snapshot)
            .await;
        assert!(
            matches!(direct, Err(Error::BluetoothControlActive)),
            "{direct:?}"
        );
        assert!(
            matches!(guarded, Err(Error::BluetoothControlActive)),
            "{guarded:?}"
        );
        assert!(radio.transport.0.writes().is_empty(), "unexpected I/O");
        radio.transport.0.assert_complete();
        Ok(())
    }

    /// Makes the `W` frame with which the radio returns a page.
    fn build_w_response(page: u16, data: &[u8; programming::PAGE_SIZE]) -> Vec<u8> {
        let [page_hi, page_lo] = page.to_be_bytes();
        let mut response = vec![b'W', page_hi, page_lo, 0, 0];
        response.extend_from_slice(data);
        response
    }

    const AE: &[u8] = b"AE SYN00001,K01\r";
    const OTHER_AE: &[u8] = b"AE SYN00002,K01\r";

    /// Model, firmware and serial number `AE`.
    fn identify(mock: &mut MockTransport, serial: &[u8]) {
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03\r");
        mock.expect(b"AE\r", serial);
    }

    /// One read of page 0x10 from the radio `AE`. The radio `after` answers on
    /// the new connection.
    fn read_page_of_radio(
        mock: &mut MockTransport,
        stored: &[u8; programming::PAGE_SIZE],
        after: &[u8],
    ) -> TestResult {
        identify(mock, AE);
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        let read = programming::build_read_command(programming::McpPage::new(0x10)?);
        mock.expect(&read, build_w_response(0x10, stored));
        mock.expect(&[programming::ACK], &[programming::ACK]);
        mock.expect(&[programming::EXIT], &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"AE\r", after);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn another_radio_after_programming_mode_is_refused() -> TestResult {
        let beep = menu_field("radio.Beep").ok_or("registry entry missing: radio.Beep")?;
        let mut mock = MockTransport::new();
        read_page_of_radio(&mut mock, &[0; programming::PAGE_SIZE], OTHER_AE)?;
        let mut radio = Radio::new(mock);

        let result = radio.read_menu_snapshot(&[beep]).await;
        assert!(result.is_err(), "another radio was accepted: {result:?}");
        assert!(
            radio.cat_recovery_required(),
            "the handle must refuse the other radio"
        );
        radio.transport.assert_complete();
        radio.transport.assert_reopen_script_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn patches_go_only_into_the_radio_of_their_snapshot() -> TestResult {
        let beep = menu_field("radio.Beep").ok_or("registry entry missing: radio.Beep")?;
        let mut mock = MockTransport::new();
        read_page_of_radio(&mut mock, &[0; programming::PAGE_SIZE], AE)?;
        let snapshot = Radio::new(mock).read_menu_snapshot(&[beep]).await?;
        let mut planner = PatchPlanner::new();
        beep.plan_value(&mut planner, FieldValue::Bool(true))?;
        let patches = planner.finish()?;

        let mut mock = MockTransport::new();
        identify(&mut mock, OTHER_AE);
        let mut other = Radio::new(mock);
        let result = other
            .compare_exchange_menu_patches(&patches, &snapshot)
            .await;
        assert!(
            matches!(
                result,
                Err(Error::RadioIdentityMismatch { ref expected, ref actual })
                    if expected.serial_number().as_str() == "SYN00001"
                        && actual.serial_number().as_str() == "SYN00002"
            ),
            "{result:?}"
        );
        other.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn read_menu_snapshot_fetches_only_the_span_and_decodes() -> TestResult {
        let beep = menu_field("radio.Beep").ok_or("registry entry missing: radio.Beep")?;
        let volume =
            menu_field("radio.BeepVolume").ok_or("registry entry missing: radio.BeepVolume")?;

        let mut stored = [0_u8; programming::PAGE_SIZE];
        stored[0x71] = 1;
        stored[0x72] = 3;

        let mut mock = MockTransport::new();
        read_page_of_radio(&mut mock, &stored, AE)?;
        let mut radio = Radio::new(mock);

        let snapshot = radio.read_menu_snapshot(&[beep, volume]).await?;
        assert_eq!(
            snapshot.pages().len(),
            1,
            "both fields share one page, read exactly once"
        );
        let value = snapshot.value(beep)?;
        assert!(
            matches!(value, DecodedFieldValue::Bool(true)),
            "beep must decode from the fetched page: {value:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn read_menu_snapshot_is_a_no_op_for_no_fields() -> TestResult {
        let mut radio = Radio::new(MockTransport::new());
        let snapshot = radio.read_menu_snapshot(&[]).await?;
        assert_eq!(snapshot.pages(), []);
        radio.transport.assert_complete();
        Ok(())
    }

    #[test]
    fn menu_snapshot_preserves_off_menu_stored_values() -> TestResult {
        let pf1 = menu_field("radio.Pf1PfKey").ok_or("registry entry missing: radio.Pf1PfKey")?;
        let mut stored = [0_u8; programming::PAGE_SIZE];
        stored[0x7A] = 31;
        let snapshot =
            MenuFieldSnapshot::from_pages(vec![(programming::McpPage::new(0x10)?, stored)])?;

        assert_eq!(snapshot.stored_value(pf1)?, DecodedFieldValue::Unsigned(31));
        assert!(
            snapshot.value(pf1).is_err(),
            "the strict writable-domain decoder must remain available"
        );
        Ok(())
    }

    #[test]
    fn menu_snapshot_never_invents_values_for_unfetched_pages() -> TestResult {
        let beep = menu_field("radio.Beep").ok_or("registry entry missing: radio.Beep")?;
        let snapshot = MenuFieldSnapshot::from_pages(Vec::new())?;
        let expected = SchemaError::SnapshotPageMissing {
            field: "radio.Beep",
            page: programming::McpPage::new(0x10)?,
        };

        assert_eq!(snapshot.value(beep), Err(expected.clone()));
        assert_eq!(snapshot.stored_value(beep), Err(expected));

        let bitmap = menu_field("radio.PoweronBitmap")
            .ok_or("registry entry missing: radio.PoweronBitmap")?;
        let first_page = programming::McpPage::new(0x500)?;
        let partial =
            MenuFieldSnapshot::from_pages(vec![(first_page, [0_u8; programming::PAGE_SIZE])])?;
        assert_eq!(
            partial.stored_value(bitmap),
            Err(SchemaError::SnapshotPageMissing {
                field: "radio.PoweronBitmap",
                page: programming::McpPage::new(0x501)?,
            }),
            "every page of a multi-page field must be present"
        );
        Ok(())
    }

    #[tokio::test]
    async fn compare_exchange_menu_patches_requires_snapshot_coverage() -> TestResult {
        let beep = menu_field("radio.Beep").ok_or("registry entry missing: radio.Beep")?;
        let mut planner = PatchPlanner::new();
        let _chained = planner.set(&beep.descriptor, FieldValue::Bool(false))?;
        let patches = planner.finish()?;
        let empty_snapshot = MenuFieldSnapshot::from_pages(Vec::new())?;

        let mut mock = MockTransport::new();
        identify(&mut mock, AE);
        let mut radio = Radio::new(mock);

        let result = radio
            .compare_exchange_menu_patches(&patches, &empty_snapshot)
            .await;
        assert!(
            matches!(
                result,
                Err(Error::McpSnapshotPageMissing { page }) if page.as_raw() == 0x10
            ),
            "a patched page absent from the snapshot must be refused: {result:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn compare_exchange_menu_patches_builds_exchanges_from_the_snapshot() -> TestResult {
        let beep = menu_field("radio.Beep").ok_or("registry entry missing: radio.Beep")?;
        let mut planner = PatchPlanner::new();
        let _chained = planner.set(&beep.descriptor, FieldValue::Bool(false))?;
        let patches = planner.finish()?;

        let mut stored = [0_u8; programming::PAGE_SIZE];
        stored[0x71] = 1;
        let mut replacement = stored;
        replacement[0x71] = 0;
        let snapshot =
            MenuFieldSnapshot::from_pages(vec![(programming::McpPage::new(0x10)?, stored)])?;

        let mut mock = MockTransport::new();
        identify(&mut mock, AE);
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        let read = programming::build_read_command(programming::McpPage::new(0x10)?);
        mock.expect(&read, build_w_response(0x10, &stored));
        mock.expect(&[programming::ACK], &[programming::ACK]);
        let write = programming::build_write_command(
            programming::WritableMcpPage::new(0x10)?,
            &replacement,
        );
        mock.expect(&write, &[programming::ACK]);
        mock.expect(&read, build_w_response(0x10, &replacement));
        mock.expect(&[programming::ACK], &[programming::ACK]);
        mock.expect(&[programming::EXIT], &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"AE\r", AE);
        let mut radio = Radio::new(mock);

        let written = radio
            .compare_exchange_menu_patches(&patches, &snapshot)
            .await?;
        assert_eq!(written, vec![programming::WritableMcpPage::new(0x10)?]);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn verify_mcp_schema_target_accepts_the_qualified_radio() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03\r");
        let mut radio = Radio::new(mock);
        radio.verify_mcp_schema_target().await?;
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn verify_mcp_schema_target_refuses_unqualified_firmware() -> TestResult {
        // `1.03`, `1.03.000` and `1.03.AZM` have the same memory layout. That of any
        // other version is unknown.
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.04\r");
        let mut radio = Radio::new(mock);
        let result = radio.verify_mcp_schema_target().await;
        assert!(
            matches!(
                result,
                Err(Error::McpUnsupportedSchemaTarget { ref actual_firmware, .. })
                    if actual_firmware.as_str() == "1.04"
            ),
            "unqualified firmware must be refused before MCP entry: {result:?}"
        );
        radio.transport.assert_complete();
        Ok(())
    }
}
