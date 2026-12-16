//! Schema-driven MCP menu writes.
//!
//! This module bridges [`PatchSet`] to the radio's
//! sparse page read/modify/write primitive. Callers can plan many field
//! changes first, then apply every touched page during one MCP programming
//! session without downloading or uploading a complete memory image.

use crate::error::Error;
use crate::memory::menu_fields::MenuField;
use crate::memory::schema::SchemaError;
use crate::memory::{
    MCP_D75_SCHEMA_FIRMWARE, MCP_D75_SCHEMA_FIRMWARE_IDENTITIES, MCP_D75_SCHEMA_MODEL, PatchSet,
    is_supported_mcp_d75_schema_target,
};
use crate::protocol::programming::{self, McpPage, WritableMcpPage};
use kenwood_schema::{DecodedFieldValue, ValueDomain};
use kenwood_transport::Transport;

use super::programming::McpPageExchange;
use super::{Radio, mcp_offsets};

/// Sparse MCP snapshot covering a chosen set of menu fields.
///
/// [`Radio::read_menu_snapshot`] and [`crate::MemoryImage::menu_snapshot`]
/// copy complete pages. Field values decode on demand, and the raw pages
/// serve as the expected bytes for [`Radio::compare_exchange_menu_patches`].
#[derive(Debug)]
pub struct MenuFieldSnapshot {
    /// Complete source pages in ascending address order.
    pages: Vec<(McpPage, [u8; programming::PAGE_SIZE])>,
}

impl MenuFieldSnapshot {
    /// Build a snapshot from already-fetched pages.
    ///
    /// For callers that cache pages across operations (an FFI layer keeping
    /// its own snapshot protocol, or an offline re-decode after locally
    /// applying a patch) and need the same on-demand typed decoding that
    /// [`Radio::read_menu_snapshot`] returns.
    ///
    /// # Errors
    ///
    /// Returns [`Error::McpSnapshotDuplicatePage`] for any repeated address,
    /// even when the two copies have identical bytes.
    pub fn from_pages(
        mut pages: Vec<(McpPage, [u8; programming::PAGE_SIZE])>,
    ) -> Result<Self, Error> {
        pages.sort_unstable_by_key(|(page, _)| *page);
        for [(page, _), (next, _)] in pages.array_windows() {
            if page == next {
                return Err(Error::McpSnapshotDuplicatePage { page: *page });
            }
        }
        Ok(Self { pages })
    }

    /// Decode one menu field from the snapshot.
    ///
    /// Every page occupied by the field must be present in the snapshot.
    ///
    /// # Errors
    ///
    /// Returns [`SchemaError::SnapshotPageMissing`] when any required page was
    /// not fetched, or the schema decode error for malformed or out-of-domain
    /// stored bytes.
    pub fn value(&self, field: &MenuField) -> Result<DecodedFieldValue, SchemaError> {
        self.decode(field, ValueDomain::Writable)
    }

    /// Decode one menu field exactly as stored in the snapshot.
    ///
    /// Unlike [`Self::value`], this preserves raw values that the radio stores
    /// outside the official writable menu domain. Storage-shape validation is
    /// still enforced, and the write planner remains strict.
    ///
    /// # Errors
    ///
    /// Returns [`SchemaError::SnapshotPageMissing`] when any required page was
    /// not fetched, or the schema decode error for malformed stored bytes or
    /// an invalid field descriptor.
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

    /// Complete source pages in ascending address order.
    #[must_use]
    pub fn pages(&self) -> &[(McpPage, [u8; programming::PAGE_SIZE])] {
        &self.pages
    }

    /// The fetched bytes for one page, when it was part of the read set.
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
    /// Copy every complete page spanned by the selected menu fields.
    ///
    /// Repeated and overlapping fields share one copy of each page. An empty
    /// selection produces an empty snapshot. The snapshot retains its bytes
    /// across later edits to this image. Use it to preview a
    /// [`MenuRestore`](crate::memory::backup::MenuRestore) offline.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Schema`] if a field extends outside the image.
    pub fn menu_snapshot(&self, fields: &[&MenuField]) -> Result<MenuFieldSnapshot, Error> {
        let (data, _) = self.as_raw().as_chunks::<{ programming::PAGE_SIZE }>();
        let mut pages = Vec::new();
        for page in menu_pages(fields)? {
            let bytes = data
                .get(usize::from(page.as_raw()))
                .unwrap_or_else(|| unreachable!("validated page in a complete memory image"));
            pages.push((page, *bytes));
        }
        Ok(MenuFieldSnapshot { pages })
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

    /// Apply schema-generated menu patches in one MCP programming session.
    ///
    /// Every touched page is freshly read before any write. Patches own only
    /// their declared bits, so unrelated settings sharing a byte are
    /// preserved. Only pages whose resulting contents differ are written,
    /// and each write uses the normal MCP read-back verification.
    ///
    /// An empty patch set is a no-op and does not enter programming mode. The
    /// returned page numbers are the pages that were actually written.
    ///
    /// Patch sets built by [`PatchPlanner`](crate::memory::PatchPlanner) are
    /// validated at plan time and can never address the factory-calibration
    /// region; the radio layer still independently re-checks every requested
    /// page before any I/O.
    ///
    /// # Errors
    ///
    /// Returns [`Error::BluetoothControlActive`] before I/O if the patch
    /// would disable the current Bluetooth connection.
    /// Returns [`Error::McpUnsupportedSchemaTarget`] before entering MCP if
    /// the connected radio does not report the exact model and one of the
    /// CAT firmware identities qualified for the generated offsets.
    /// Returns [`Error::McpWriteProtected`] before I/O if the page set
    /// touches the factory-calibration region. Other errors report MCP entry,
    /// page read, verified write, exit, or reconnect failures. If a write or
    /// its verification fails partway through the batch, pages written
    /// earlier in the same session remain changed on the radio.
    pub async fn apply_menu_patches_via_mcp(
        &mut self,
        patches: &PatchSet,
    ) -> Result<Vec<WritableMcpPage>, Error> {
        let pages: Vec<WritableMcpPage> = patches.pages().collect();
        if pages.is_empty() {
            return Ok(Vec::new());
        }

        self.check_menu_bluetooth(patches)?;
        self.verify_mcp_schema_target().await?;

        self.modify_memory_pages(&pages, |page, data| {
            if let Some(page_patch) = patches.page(page) {
                page_patch.apply_to_page(data);
            }
        })
        .await
    }

    /// Read a sparse, typed snapshot of the given menu fields.
    ///
    /// Computes the exact page span of every field (multi-byte fields can
    /// span pages), proves the MCP schema target, fetches only those pages
    /// in one programming session, and returns a [`MenuFieldSnapshot`] that
    /// decodes values on demand and doubles as the expected bytes for
    /// [`Radio::compare_exchange_menu_patches`].
    ///
    /// An empty field list returns an empty snapshot without any I/O.
    ///
    /// # Errors
    ///
    /// Returns [`Error::McpUnsupportedSchemaTarget`] before MCP entry for an
    /// unqualified radio, [`Error::Schema`] for a field whose span leaves
    /// the image, and MCP entry, page-read, exit, or reconnect errors from
    /// the sparse read.
    pub async fn read_menu_snapshot(
        &mut self,
        fields: &[&MenuField],
    ) -> Result<MenuFieldSnapshot, Error> {
        if fields.is_empty() {
            return MenuFieldSnapshot::from_pages(Vec::new());
        }

        let span = menu_pages(fields)?;
        self.verify_mcp_schema_target().await?;
        let pages = self.read_sparse_memory_pages(&span).await?;
        MenuFieldSnapshot::from_pages(pages)
    }

    /// Apply menu patches only if the radio's pages still match a snapshot.
    ///
    /// The stale-safe sibling of [`Radio::apply_menu_patches_via_mcp`]: each
    /// patched page's expected bytes come from `snapshot`, the patch is
    /// applied on top to form the replacement, and the whole batch goes
    /// through the compare-exchange primitive, which re-reads every page
    /// live and writes nothing on any mismatch.
    ///
    /// An empty patch set is a no-op and does not enter programming mode.
    /// Returns the pages that were written.
    ///
    /// # Errors
    ///
    /// Returns [`Error::BluetoothControlActive`] before I/O if the patch
    /// would disable the current Bluetooth connection.
    /// Returns [`Error::McpUnsupportedSchemaTarget`] before MCP entry for an
    /// unqualified radio, [`Error::McpSnapshotPageMissing`] when a patched
    /// page was never read into the snapshot, and
    /// [`Error::McpPageExchange`] wrapping the compare-exchange outcome
    /// (including which pages may already have changed on a partial
    /// failure).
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
        self.verify_mcp_schema_target().await?;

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

    /// Prove the connected radio is the exact MCP-D75 schema target.
    ///
    /// Runs the `ID` and `FV` identity exchanges and checks them against the
    /// generated schema's qualified model and firmware list. Registry-driven
    /// MCP operations run this internally; standalone callers can use it to
    /// fail fast before composing their own MCP work.
    ///
    /// # Errors
    ///
    /// Returns [`Error::McpUnsupportedSchemaTarget`] for any other model or
    /// firmware, and propagates identity-exchange failures.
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

    /// Build one MCP `W` response frame for a full page.
    fn build_w_response(page: u16, data: &[u8; programming::PAGE_SIZE]) -> Vec<u8> {
        let [page_hi, page_lo] = page.to_be_bytes();
        let mut response = vec![b'W', page_hi, page_lo, 0, 0];
        response.extend_from_slice(data);
        response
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
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03\r");
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        let read = programming::build_read_command(programming::McpPage::new(0x10)?);
        mock.expect(&read, build_w_response(0x10, &stored));
        mock.expect(&[programming::ACK], &[programming::ACK]);
        mock.expect(&[programming::EXIT], &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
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
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03\r");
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
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03\r");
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
        // Note: all three qualified identities (1.03, 1.03.000, 1.03.AZM)
        // share the stock memory layout and pass; a future vendor release
        // must be refused until its offsets are re-qualified.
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
