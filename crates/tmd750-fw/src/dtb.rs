//! The device tree of the kernel, which describes the hardware of the operation
//! panel to Linux.
//!
//! A boot image (FIP) of firmware 1.02 holds it at `0x630FE`.
//! [`FirmwareFile`](crate::release::FirmwareFile) reads it from a file as the
//! [`Part::DeviceTree`](crate::release::Part::DeviceTree), and
//! [`parse_dtb_info`] tells what is in it.

use crate::{Error, Result};

/// Offset of the kernel's device tree in a boot image of firmware 1.02.
pub(crate) const FIP_KERNEL_DTB_OFFSET: u64 = 0x630FE;

/// Length in bytes above which a device tree is refused.
pub const MAX_DTB_SIZE: usize = 16 << 20;

const FDT_MAGIC: u32 = 0xD00D_FEED;
const FDT_HEADER_PREFIX_LEN: usize = 24;
const FDT_HEADER_LEN_V16: usize = 36;
const FDT_HEADER_LEN: usize = 40;
const FDT_VERSION_V16: u32 = 16;
const FDT_VERSION_V17: u32 = 17;
const FDT_FIRST_SUPPORTED_VERSION: u32 = FDT_VERSION_V16;
const FDT_LAST_SUPPORTED_VERSION: u32 = FDT_VERSION_V17;
const FDT_BEGIN_NODE: u32 = 1;
const FDT_END_NODE: u32 = 2;
const FDT_PROP: u32 = 3;
const FDT_NOP: u32 = 4;
const FDT_END: u32 = 9;
const FDT_RSVMAP_TERMINATOR_LEN: u64 = 16;

const fn header_len(version: u32) -> usize {
    if version == FDT_VERSION_V16 {
        FDT_HEADER_LEN_V16
    } else {
        FDT_HEADER_LEN
    }
}

/// The header of a device tree, which gives the place of its three blocks.
///
/// Offsets count from the start of the device tree.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FdtHeader {
    totalsize: u32,
    /// The nodes and their properties.
    off_dt_struct: u32,
    /// Version 16 does not store it: it is the distance to the strings.
    size_dt_struct: u32,
    /// The names of the properties.
    off_dt_strings: u32,
    size_dt_strings: u32,
    /// The list of reserved memory.
    off_mem_rsvmap: u32,
}

impl FdtHeader {
    /// Parse the header at the start of `bytes`. The blocks need not be there.
    ///
    /// # Errors
    /// Returns [`Error::InvalidDtb`] when `bytes` end before the header does,
    /// when they do not start with `D0 0D FE ED`, for another version than 16 or
    /// 17, and when a block is not aligned, overlaps another one or lies outside
    /// the total length.
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self> {
        let prefix = bytes
            .get(..FDT_HEADER_PREFIX_LEN)
            .ok_or_else(|| Error::InvalidDtb {
                reason: "device tree header is truncated".to_owned(),
            })?;
        let magic = read_u32_be(prefix, 0)?;
        if magic != FDT_MAGIC {
            return Err(Error::InvalidDtb {
                reason: format!("device tree magic {magic:08x} is not {FDT_MAGIC:08x}"),
            });
        }
        let version = read_u32_be(prefix, 20)?;
        if !(FDT_FIRST_SUPPORTED_VERSION..=FDT_LAST_SUPPORTED_VERSION).contains(&version) {
            return Err(Error::InvalidDtb {
                reason: format!("unsupported device tree version {version}"),
            });
        }
        let length = header_len(version);
        let header = bytes.get(..length).ok_or_else(|| Error::InvalidDtb {
            reason: "device tree header is truncated".to_owned(),
        })?;
        let totalsize = read_u32_be(header, 4)?;
        let header_len_u32 = u32::try_from(length).map_err(|_| Error::InvalidDtb {
            reason: "header length does not fit in u32".to_owned(),
        })?;
        if totalsize < header_len_u32 {
            return Err(Error::InvalidDtb {
                reason: format!("device tree total size {totalsize} is smaller than the header"),
            });
        }
        let off_dt_struct = read_u32_be(header, 8)?;
        let off_dt_strings = read_u32_be(header, 12)?;
        let off_mem_rsvmap = read_u32_be(header, 16)?;
        let last_comp_version = read_u32_be(header, 24)?;
        if !(FDT_FIRST_SUPPORTED_VERSION..=version).contains(&last_comp_version) {
            return Err(Error::InvalidDtb {
                reason: format!(
                    "device tree last compatible version {last_comp_version} is unsupported for version {version}"
                ),
            });
        }
        let size_dt_strings = read_u32_be(header, 32)?;
        let size_dt_struct = if version == FDT_VERSION_V16 {
            off_dt_strings
                .checked_sub(off_dt_struct)
                .ok_or_else(|| Error::InvalidDtb {
                    reason: "strings block precedes structure block".to_owned(),
                })?
        } else {
            read_u32_be(header, 36)?
        };
        let parsed = Self {
            totalsize,
            off_dt_struct,
            size_dt_struct,
            off_dt_strings,
            size_dt_strings,
            off_mem_rsvmap,
        };
        parsed.validate_layout(length)?;
        Ok(parsed)
    }

    /// Length of the device tree in bytes, with its header.
    ///
    /// # Errors
    /// Returns [`Error::InvalidDtb`] when the length does not fit in `usize`.
    pub(crate) fn total_len(&self) -> Result<usize> {
        usize::try_from(self.totalsize).map_err(|_| Error::InvalidDtb {
            reason: "device tree total size does not fit in usize".to_owned(),
        })
    }

    fn validate_layout(&self, header_len: usize) -> Result<()> {
        let header_len_u32 = u32::try_from(header_len).map_err(|_| Error::InvalidDtb {
            reason: "header length does not fit in u32".to_owned(),
        })?;
        let total = u64::from(self.totalsize);
        let header = u64::from(header_len_u32);
        let rsvmap = u64::from(self.off_mem_rsvmap);
        let struct_start = u64::from(self.off_dt_struct);
        let struct_end = struct_start
            .checked_add(u64::from(self.size_dt_struct))
            .ok_or_else(|| Error::InvalidDtb {
                reason: "structure block end overflow".to_owned(),
            })?;
        let strings_start = u64::from(self.off_dt_strings);
        let strings_end = strings_start
            .checked_add(u64::from(self.size_dt_strings))
            .ok_or_else(|| Error::InvalidDtb {
                reason: "strings block end overflow".to_owned(),
            })?;
        if !self.off_dt_struct.is_multiple_of(4) {
            return Err(Error::InvalidDtb {
                reason: format!("structure block offset {struct_start} is not 4-byte aligned"),
            });
        }
        if !self.size_dt_struct.is_multiple_of(4) {
            let struct_size = self.size_dt_struct;
            return Err(Error::InvalidDtb {
                reason: format!("structure block size {struct_size} is not a multiple of 4"),
            });
        }
        if !self.off_mem_rsvmap.is_multiple_of(8) {
            return Err(Error::InvalidDtb {
                reason: format!("memory reservation offset {rsvmap} is not 8-byte aligned"),
            });
        }
        if rsvmap < header {
            return Err(Error::InvalidDtb {
                reason: "memory reservation block overlaps the header".to_owned(),
            });
        }
        let rsvmap_min_end = rsvmap
            .checked_add(FDT_RSVMAP_TERMINATOR_LEN)
            .ok_or_else(|| Error::InvalidDtb {
                reason: "memory reservation block end overflow".to_owned(),
            })?;
        if rsvmap_min_end > total {
            return Err(Error::InvalidDtb {
                reason: "memory reservation block is outside the declared blob".to_owned(),
            });
        }
        if struct_start < rsvmap_min_end {
            return Err(Error::InvalidDtb {
                reason: "structure block overlaps the memory reservation block".to_owned(),
            });
        }
        if struct_end > total {
            return Err(Error::InvalidDtb {
                reason: "structure block is outside the declared blob".to_owned(),
            });
        }
        if strings_start < struct_end {
            return Err(Error::InvalidDtb {
                reason: "strings block overlaps the structure block".to_owned(),
            });
        }
        if strings_end > total {
            return Err(Error::InvalidDtb {
                reason: "strings block is outside the declared blob".to_owned(),
            });
        }
        Ok(())
    }
}

/// What [`parse_dtb_info`] reads from a device tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DtbInfo {
    model: Option<String>,
    compatible: Vec<String>,
    bootargs: Option<String>,
    stdout_path: Option<String>,
    memory_base: Option<u64>,
    memory_size: Option<u64>,
    address_cells: u32,
    size_cells: u32,
}

impl DtbInfo {
    /// Name of the hardware: `model` of the root node.
    #[must_use]
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    /// Names that drivers look for, the most specific one first: `compatible`
    /// of the root node.
    #[must_use]
    pub fn compatible(&self) -> &[String] {
        &self.compatible
    }

    /// Arguments of the kernel: `/chosen/bootargs`.
    #[must_use]
    pub fn bootargs(&self) -> Option<&str> {
        self.bootargs.as_deref()
    }

    /// Device of the console: `/chosen/stdout-path`.
    #[must_use]
    pub fn stdout_path(&self) -> Option<&str> {
        self.stdout_path.as_deref()
    }

    /// Address at which the first memory region starts.
    #[must_use]
    pub const fn memory_base(&self) -> Option<u64> {
        self.memory_base
    }

    /// Length of the first memory region in bytes.
    #[must_use]
    pub const fn memory_size(&self) -> Option<u64> {
        self.memory_size
    }

    /// Number of 32-bit words in an address. Two unless the root node says
    /// something else.
    #[must_use]
    pub const fn address_cells(&self) -> u32 {
        self.address_cells
    }

    /// Number of 32-bit words in a length. One unless the root node says
    /// something else.
    #[must_use]
    pub const fn size_cells(&self) -> u32 {
        self.size_cells
    }
}

impl Default for DtbInfo {
    fn default() -> Self {
        Self {
            model: None,
            compatible: Vec::new(),
            bootargs: None,
            stdout_path: None,
            memory_base: None,
            memory_size: None,
            address_cells: 2,
            size_cells: 1,
        }
    }
}

/// Read the model, the arguments of the kernel and the memory from a device
/// tree in the [flattened format].
///
/// `dtb` is the device tree and nothing else. The memory region is the first
/// one of the first node below the root with the name `memory` or `memory@…`.
///
/// # Errors
/// Returns [`Error::InvalidDtb`]
///
/// - when `dtb` does not start with `D0 0D FE ED`, has another version of the
///   format than 16 or 17, or another length than its header says,
/// - when it is longer than [`MAX_DTB_SIZE`],
/// - when a block is malformed, not aligned, overlaps another one or lies
///   outside the total length,
/// - when a property follows a child of its node, and
/// - when an address or a length of the memory does not have one or two words.
///
/// [flattened format]: https://devicetree-specification.readthedocs.io/en/stable/flattened-format.html
///
/// ```
/// use tmd750_fw::dtb::parse_dtb_info;
///
/// let mut blob = Vec::new();
/// for word in [
///     0xD00D_FEED_u32,
///     72,
///     56,
///     72,
///     40,
///     17,
///     16,
///     0,
///     0,
///     16,
/// ] {
///     blob.extend_from_slice(&word.to_be_bytes());
/// }
/// blob.extend_from_slice(&[0_u8; 16]);
/// for word in [1_u32, 0, 2, 9] {
///     blob.extend_from_slice(&word.to_be_bytes());
/// }
/// let info = parse_dtb_info(&blob)?;
/// assert_eq!(info.address_cells(), 2, "default address cells");
/// assert_eq!(info.size_cells(), 1, "default size cells");
/// # Ok::<(), tmd750_fw::Error>(())
/// ```
pub fn parse_dtb_info(dtb: &[u8]) -> Result<DtbInfo> {
    let actual = dtb.len();
    if actual > MAX_DTB_SIZE {
        return Err(Error::InvalidDtb {
            reason: format!("device tree exceeds {MAX_DTB_SIZE} bytes"),
        });
    }
    let header = FdtHeader::parse(dtb)?;
    let total = header.total_len()?;
    if actual != total {
        return Err(Error::InvalidDtb {
            reason: format!("device tree is {actual} bytes, header claims {total}"),
        });
    }
    let structure = block_slice(
        dtb,
        header.off_dt_struct,
        header.size_dt_struct,
        "structure block",
    )?;
    let strings = block_slice(
        dtb,
        header.off_dt_strings,
        header.size_dt_strings,
        "strings block",
    )?;
    validate_memory_reservation(dtb, &header)?;
    let mut info = DtbInfo::default();
    StructureParser::new(structure, strings).parse(&mut info)?;
    Ok(info)
}

fn block_slice<'a>(blob: &'a [u8], offset: u32, length: u32, what: &str) -> Result<&'a [u8]> {
    let start = usize::try_from(offset).map_err(|_| Error::InvalidDtb {
        reason: format!("{what} offset does not fit in usize"),
    })?;
    let length = usize::try_from(length).map_err(|_| Error::InvalidDtb {
        reason: format!("{what} length does not fit in usize"),
    })?;
    let end = start.checked_add(length).ok_or_else(|| Error::InvalidDtb {
        reason: format!("{what} end overflow"),
    })?;
    blob.get(start..end).ok_or_else(|| Error::InvalidDtb {
        reason: format!("{what} is outside the declared blob"),
    })
}

fn validate_memory_reservation(blob: &[u8], header: &FdtHeader) -> Result<()> {
    let start = usize::try_from(header.off_mem_rsvmap).map_err(|_| Error::InvalidDtb {
        reason: "memory reservation offset does not fit in usize".to_owned(),
    })?;
    let struct_start = usize::try_from(header.off_dt_struct).map_err(|_| Error::InvalidDtb {
        reason: "structure offset does not fit in usize".to_owned(),
    })?;
    let mut cursor = start;
    loop {
        let entry_end = cursor.checked_add(16).ok_or_else(|| Error::InvalidDtb {
            reason: "memory reservation entry end overflow".to_owned(),
        })?;
        let entry = blob
            .get(cursor..entry_end)
            .ok_or_else(|| Error::InvalidDtb {
                reason: "memory reservation block is truncated".to_owned(),
            })?;
        let address = read_u64_be(entry, 0)?;
        let size = read_u64_be(entry, 8)?;
        cursor = entry_end;
        if address == 0 && size == 0 {
            break;
        }
    }
    if cursor > struct_start {
        return Err(Error::InvalidDtb {
            reason: "memory reservation block overlaps the structure block".to_owned(),
        });
    }
    Ok(())
}

struct StructureParser<'a> {
    structure: &'a [u8],
    strings: &'a [u8],
    path: Vec<String>,
    cursor: usize,
    depth: usize,
    seen_root: bool,
    after_child: bool,
    ended: bool,
}

impl<'a> StructureParser<'a> {
    const fn new(structure: &'a [u8], strings: &'a [u8]) -> Self {
        Self {
            structure,
            strings,
            path: Vec::new(),
            cursor: 0,
            depth: 0,
            seen_root: false,
            after_child: false,
            ended: false,
        }
    }

    fn parse(mut self, info: &mut DtbInfo) -> Result<()> {
        while self.cursor < self.structure.len() {
            let token = read_u32_be(self.structure, self.cursor)?;
            self.cursor = self
                .cursor
                .checked_add(4)
                .ok_or_else(|| Error::InvalidDtb {
                    reason: "structure cursor overflow".to_owned(),
                })?;
            match token {
                FDT_BEGIN_NODE => self.begin_node()?,
                FDT_END_NODE => self.end_node()?,
                FDT_PROP => self.property(info)?,
                FDT_NOP => {}
                FDT_END => {
                    self.end()?;
                    break;
                }
                other => {
                    return Err(Error::InvalidDtb {
                        reason: format!("unknown FDT token {other}"),
                    });
                }
            }
        }
        if !self.ended {
            if !self.seen_root {
                return Err(Error::InvalidDtb {
                    reason: "structure block has no root node".to_owned(),
                });
            }
            return Err(Error::InvalidDtb {
                reason: "structure block has no end token".to_owned(),
            });
        }
        Ok(())
    }

    fn begin_node(&mut self) -> Result<()> {
        if self.depth == 0 {
            if self.seen_root {
                return Err(Error::InvalidDtb {
                    reason: "structure block has multiple root nodes".to_owned(),
                });
            }
            self.seen_root = true;
        }
        let (name, next) = read_c_string(self.structure, self.cursor)?;
        if self.depth == 0 && !name.is_empty() {
            return Err(Error::InvalidDtb {
                reason: "root node name is not empty".to_owned(),
            });
        }
        self.cursor = align4(next)?;
        if self.cursor > self.structure.len() {
            return Err(Error::InvalidDtb {
                reason: "node name padding is outside the structure block".to_owned(),
            });
        }
        self.path.push(name);
        self.after_child = false;
        self.depth = self.depth.checked_add(1).ok_or_else(|| Error::InvalidDtb {
            reason: "node depth overflow".to_owned(),
        })?;
        Ok(())
    }

    fn end_node(&mut self) -> Result<()> {
        if self.depth == 0 {
            return Err(Error::InvalidDtb {
                reason: "unmatched end node token".to_owned(),
            });
        }
        self.depth -= 1;
        self.after_child = true;
        let _popped = self.path.pop().ok_or_else(|| Error::InvalidDtb {
            reason: "node stack underflow".to_owned(),
        })?;
        Ok(())
    }

    fn property(&mut self, info: &mut DtbInfo) -> Result<()> {
        if self.after_child {
            return Err(Error::InvalidDtb {
                reason: "node property follows a child node".to_owned(),
            });
        }
        if self.depth == 0 {
            return Err(Error::InvalidDtb {
                reason: "property is outside a node".to_owned(),
            });
        }
        let length = usize::try_from(read_u32_be(self.structure, self.cursor)?).map_err(|_| {
            Error::InvalidDtb {
                reason: "property length does not fit in usize".to_owned(),
            }
        })?;
        let name_offset = read_u32_be(
            self.structure,
            self.cursor
                .checked_add(4)
                .ok_or_else(|| Error::InvalidDtb {
                    reason: "property name offset overflow".to_owned(),
                })?,
        )?;
        self.cursor = self
            .cursor
            .checked_add(8)
            .ok_or_else(|| Error::InvalidDtb {
                reason: "property header end overflow".to_owned(),
            })?;
        let value_end = self
            .cursor
            .checked_add(length)
            .ok_or_else(|| Error::InvalidDtb {
                reason: "property value end overflow".to_owned(),
            })?;
        let value =
            self.structure
                .get(self.cursor..value_end)
                .ok_or_else(|| Error::InvalidDtb {
                    reason: "property value is outside the structure block".to_owned(),
                })?;
        self.cursor = align4(value_end)?;
        if self.cursor > self.structure.len() {
            return Err(Error::InvalidDtb {
                reason: "property padding is outside the structure block".to_owned(),
            });
        }
        let name = read_string_at(self.strings, name_offset)?;
        apply_property(info, &self.path, &name, value)
    }

    fn end(&mut self) -> Result<()> {
        if self.depth != 0 {
            return Err(Error::InvalidDtb {
                reason: "end token before closing all nodes".to_owned(),
            });
        }
        if !self.seen_root {
            return Err(Error::InvalidDtb {
                reason: "structure block has no root node".to_owned(),
            });
        }
        if self.cursor != self.structure.len() {
            return Err(Error::InvalidDtb {
                reason: "structure block has trailing bytes after the end token".to_owned(),
            });
        }
        self.ended = true;
        Ok(())
    }
}

fn apply_property(info: &mut DtbInfo, path: &[String], name: &str, value: &[u8]) -> Result<()> {
    let root = path.len() == 1;
    let chosen = path.len() == 2 && path.get(1).is_some_and(|node| node == "chosen");
    let memory = path.len() == 2 && path.get(1).is_some_and(|node| is_memory_node(node));
    if root {
        match name {
            "#address-cells" => info.address_cells = read_cell_count(value, "#address-cells")?,
            "#size-cells" => info.size_cells = read_cell_count(value, "#size-cells")?,
            "model" => info.model = Some(read_string_property(value)?),
            "compatible" => info.compatible = split_nul_strings(value)?,
            _ => {}
        }
    } else if chosen {
        match name {
            "bootargs" => info.bootargs = Some(read_string_property(value)?),
            "stdout-path" => info.stdout_path = Some(read_string_property(value)?),
            _ => {}
        }
    } else if memory && name == "reg" && info.memory_base.is_none() {
        let address_bytes = cell_bytes(info.address_cells, "#address-cells")?;
        let _size_bytes = cell_bytes(info.size_cells, "#size-cells")?;
        let base = read_cells(value, 0, info.address_cells)?;
        let size = read_cells(value, address_bytes, info.size_cells)?;
        info.memory_base = Some(base);
        info.memory_size = Some(size);
    }
    Ok(())
}

fn is_memory_node(name: &str) -> bool {
    name == "memory" || name.starts_with("memory@")
}

fn read_cell_count(value: &[u8], name: &str) -> Result<u32> {
    let length = value.len();
    if length != 4 {
        return Err(Error::InvalidDtb {
            reason: format!("{name} property has {length} bytes, expected 4"),
        });
    }
    read_u32_be(value, 0)
}

fn cell_bytes(cells: u32, name: &str) -> Result<usize> {
    if !matches!(cells, 1 | 2) {
        return Err(Error::InvalidDtb {
            reason: format!("{name} count {cells} is unsupported"),
        });
    }
    let cells = usize::try_from(cells).map_err(|_| Error::InvalidDtb {
        reason: format!("{name} count does not fit in usize"),
    })?;
    cells.checked_mul(4).ok_or_else(|| Error::InvalidDtb {
        reason: format!("{name} byte width overflows"),
    })
}

fn read_cells(value: &[u8], offset: usize, cells: u32) -> Result<u64> {
    match cells {
        1 => Ok(u64::from(read_u32_be(value, offset)?)),
        2 => {
            let high = u64::from(read_u32_be(value, offset)?);
            let low_offset = offset.checked_add(4).ok_or_else(|| Error::InvalidDtb {
                reason: "cell offset overflow".to_owned(),
            })?;
            let low = u64::from(read_u32_be(value, low_offset)?);
            Ok((high << 32) | low)
        }
        other => Err(Error::InvalidDtb {
            reason: format!("unsupported cell count {other}"),
        }),
    }
}

fn read_string_property(value: &[u8]) -> Result<String> {
    let end = value
        .iter()
        .position(|byte| *byte == 0)
        .ok_or_else(|| Error::InvalidDtb {
            reason: "string property is not NUL-terminated".to_owned(),
        })?;
    let terminator_end = end.checked_add(1).ok_or_else(|| Error::InvalidDtb {
        reason: "string property end overflow".to_owned(),
    })?;
    if terminator_end != value.len() {
        return Err(Error::InvalidDtb {
            reason: "string property has trailing bytes".to_owned(),
        });
    }
    let slice = value.get(..end).ok_or_else(|| Error::InvalidDtb {
        reason: "string property is out of range".to_owned(),
    })?;
    let text = std::str::from_utf8(slice).map_err(|_| Error::InvalidDtb {
        reason: "string property is not UTF-8".to_owned(),
    })?;
    Ok(text.to_owned())
}

fn split_nul_strings(value: &[u8]) -> Result<Vec<String>> {
    if !value.is_empty() && !value.ends_with(&[0]) {
        return Err(Error::InvalidDtb {
            reason: "compatible string list is not NUL-terminated".to_owned(),
        });
    }
    let mut strings = Vec::new();
    for part in value.split(|byte| *byte == 0) {
        if part.is_empty() {
            continue;
        }
        let text = std::str::from_utf8(part).map_err(|_| Error::InvalidDtb {
            reason: "compatible string is not UTF-8".to_owned(),
        })?;
        strings.push(text.to_owned());
    }
    Ok(strings)
}

fn read_string_at(strings: &[u8], offset: u32) -> Result<String> {
    let start = usize::try_from(offset).map_err(|_| Error::InvalidDtb {
        reason: "string offset does not fit in usize".to_owned(),
    })?;
    let slice = strings.get(start..).ok_or_else(|| Error::InvalidDtb {
        reason: "string offset is outside the strings block".to_owned(),
    })?;
    let end = slice
        .iter()
        .position(|byte| *byte == 0)
        .ok_or_else(|| Error::InvalidDtb {
            reason: "property name is not NUL-terminated".to_owned(),
        })?;
    let text = slice.get(..end).ok_or_else(|| Error::InvalidDtb {
        reason: "string is out of range".to_owned(),
    })?;
    if text.is_empty() {
        return Err(Error::InvalidDtb {
            reason: "property name is empty".to_owned(),
        });
    }
    std::str::from_utf8(text)
        .map(str::to_owned)
        .map_err(|_| Error::InvalidDtb {
            reason: "property name is not UTF-8".to_owned(),
        })
}

fn read_c_string(bytes: &[u8], offset: usize) -> Result<(String, usize)> {
    let slice = bytes.get(offset..).ok_or_else(|| Error::InvalidDtb {
        reason: "node name offset is outside the structure block".to_owned(),
    })?;
    let end = slice
        .iter()
        .position(|byte| *byte == 0)
        .ok_or_else(|| Error::InvalidDtb {
            reason: "node name is not NUL-terminated".to_owned(),
        })?;
    let text = slice.get(..end).ok_or_else(|| Error::InvalidDtb {
        reason: "node name is out of range".to_owned(),
    })?;
    let name = std::str::from_utf8(text)
        .map(str::to_owned)
        .map_err(|_| Error::InvalidDtb {
            reason: "node name is not UTF-8".to_owned(),
        })?;
    let next = offset
        .checked_add(end)
        .and_then(|value| value.checked_add(1))
        .ok_or_else(|| Error::InvalidDtb {
            reason: "node name offset overflow".to_owned(),
        })?;
    Ok((name, next))
}

fn read_u32_be(bytes: &[u8], offset: usize) -> Result<u32> {
    let end = offset.checked_add(4).ok_or_else(|| Error::InvalidDtb {
        reason: "u32 offset overflow".to_owned(),
    })?;
    let slice = bytes.get(offset..end).ok_or_else(|| Error::InvalidDtb {
        reason: "u32 is outside the blob".to_owned(),
    })?;
    let array = <[u8; 4]>::try_from(slice).map_err(|_| Error::InvalidDtb {
        reason: "u32 has the wrong length".to_owned(),
    })?;
    Ok(u32::from_be_bytes(array))
}

fn read_u64_be(bytes: &[u8], offset: usize) -> Result<u64> {
    let high = u64::from(read_u32_be(bytes, offset)?);
    let low_offset = offset.checked_add(4).ok_or_else(|| Error::InvalidDtb {
        reason: "u64 offset overflow".to_owned(),
    })?;
    let low = u64::from(read_u32_be(bytes, low_offset)?);
    Ok((high << 32) | low)
}

fn align4(value: usize) -> Result<usize> {
    value
        .checked_add(3)
        .map(|aligned| aligned & !3)
        .ok_or_else(|| Error::InvalidDtb {
            reason: "alignment overflow".to_owned(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{TreeBuilder, assemble_tree, device_tree};

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    fn push_u32_be(bytes: &mut Vec<u8>, value: u32) {
        bytes.extend_from_slice(&value.to_be_bytes());
    }

    /// A tree without reserved memory.
    fn assemble_dtb(structure: &[u8], strings: &[u8]) -> Vec<u8> {
        assemble_tree(structure, strings, &[0; 16])
    }

    fn write_u32_be(bytes: &mut [u8], offset: usize, value: u32) -> TestResult {
        let end = offset.checked_add(4).ok_or("offset overflow")?;
        let slice = bytes.get_mut(offset..end).ok_or("write out of range")?;
        slice.copy_from_slice(&value.to_be_bytes());
        Ok(())
    }

    fn write_u64_be(bytes: &mut [u8], offset: usize, value: u64) -> TestResult {
        let end = offset.checked_add(8).ok_or("offset overflow")?;
        let slice = bytes.get_mut(offset..end).ok_or("write out of range")?;
        slice.copy_from_slice(&value.to_be_bytes());
        Ok(())
    }

    fn reg_2_2(base: u32, size: u32) -> Vec<u8> {
        let mut reg = Vec::new();
        push_u32_be(&mut reg, 0);
        push_u32_be(&mut reg, base);
        push_u32_be(&mut reg, 0);
        push_u32_be(&mut reg, size);
        reg
    }

    fn build_valid_dtb() -> Vec<u8> {
        device_tree(&["test,board", "test,soc"])
    }

    #[test]
    fn property_order_empty_values_and_size_cap() -> TestResult {
        let mut tree = TreeBuilder::default();
        tree.begin_node("");
        tree.property("model", b"\0");
        tree.begin_node("chosen");
        tree.property("bootargs", b"\0");
        tree.end_node();
        tree.end_node();
        let info = parse_dtb_info(&tree.finish())?;
        assert_eq!(info.model(), Some(""), "explicit empty model");
        assert_eq!(info.bootargs(), Some(""), "explicit empty boot arguments");
        assert_eq!(info.stdout_path(), None, "missing stdout path");

        let mut late = TreeBuilder::default();
        late.begin_node("");
        late.begin_node("memory");
        late.property("reg", &reg_2_2(0x8000_0000, 4096));
        late.end_node();
        late.property("#address-cells", &1_u32.to_be_bytes());
        late.end_node();
        reject(&late.finish(), "root property after memory");

        let mut blob = build_valid_dtb();
        blob.resize(MAX_DTB_SIZE, 0);
        write_u32_be(&mut blob, 4, u32::try_from(MAX_DTB_SIZE)?)?;
        let _largest = parse_dtb_info(&blob)?;
        blob.push(0);
        write_u32_be(&mut blob, 4, u32::try_from(MAX_DTB_SIZE + 1)?)?;
        reject(&blob, "one byte above the limit");
        Ok(())
    }

    #[test]
    fn parse_reads_fields_and_first_memory_region() -> TestResult {
        let blob = build_valid_dtb();
        let header = FdtHeader::parse(&blob)?;
        assert_eq!(
            header.totalsize,
            u32::try_from(blob.len())?,
            "FDT total size"
        );
        let info = parse_dtb_info(&blob)?;
        assert_eq!(info.model.as_deref(), Some("Test Board"), "model");
        assert_eq!(
            info.compatible,
            ["test,board", "test,soc"],
            "compatible strings"
        );
        assert_eq!(
            info.bootargs.as_deref(),
            Some("root=/dev/vda rw"),
            "bootargs"
        );
        assert_eq!(
            info.stdout_path.as_deref(),
            Some("serial0:115200n8"),
            "stdout-path"
        );
        assert_eq!(info.memory_base, Some(0x8000_0000), "memory base");
        assert_eq!(info.memory_size, Some(0x1000_0000), "memory size");
        assert_eq!(info.address_cells, 2, "address cells");
        assert_eq!(info.size_cells, 2, "size cells");
        Ok(())
    }

    #[test]
    fn default_cell_counts_match_parser_defaults() -> TestResult {
        let defaults = DtbInfo::default();
        assert_eq!(defaults.address_cells, 2, "default address cells");
        assert_eq!(defaults.size_cells, 1, "default size cells");
        let mut builder = TreeBuilder::default();
        builder.begin_node("");
        builder.begin_node("memory");
        let mut reg = Vec::new();
        push_u32_be(&mut reg, 0);
        push_u32_be(&mut reg, 0x4000_0000);
        push_u32_be(&mut reg, 0x0800_0000);
        builder.property("reg", &reg);
        builder.end_node();
        builder.end_node();
        let blob = builder.finish();
        let info = parse_dtb_info(&blob)?;
        assert_eq!(info.address_cells, 2, "parsed address cells");
        assert_eq!(info.size_cells, 1, "parsed size cells");
        assert_eq!(info.memory_base, Some(0x4000_0000), "memory base");
        assert_eq!(info.memory_size, Some(0x0800_0000), "memory size");
        Ok(())
    }

    #[test]
    fn memory_controller_is_ignored_and_first_memory_wins() -> TestResult {
        let mut builder = TreeBuilder::default();
        builder.begin_node("");
        builder.property("#address-cells", &2_u32.to_be_bytes());
        builder.property("#size-cells", &2_u32.to_be_bytes());
        builder.begin_node("memory@80000000");
        builder.property("reg", &reg_2_2(0x8000_0000, 0x1000_0000));
        builder.end_node();
        builder.begin_node("memory-controller@1000");
        builder.property("reg", &reg_2_2(0x1000, 4096));
        builder.end_node();
        builder.begin_node("memory@90000000");
        builder.property("reg", &reg_2_2(0x9000_0000, 0x2000_0000));
        builder.end_node();
        builder.end_node();
        let blob = builder.finish();
        let info = parse_dtb_info(&blob)?;
        assert_eq!(info.memory_base, Some(0x8000_0000), "first memory base");
        assert_eq!(info.memory_size, Some(0x1000_0000), "first memory size");
        Ok(())
    }

    #[test]
    fn first_region_of_memory_node_is_selected() -> TestResult {
        let mut builder = TreeBuilder::default();
        builder.begin_node("");
        builder.property("#address-cells", &1_u32.to_be_bytes());
        builder.property("#size-cells", &1_u32.to_be_bytes());
        builder.begin_node("memory@1000");
        let mut reg = Vec::new();
        push_u32_be(&mut reg, 0x1000);
        push_u32_be(&mut reg, 0x2000);
        push_u32_be(&mut reg, 0x3000);
        push_u32_be(&mut reg, 0x4000);
        builder.property("reg", &reg);
        builder.end_node();
        builder.end_node();
        let blob = builder.finish();
        let info = parse_dtb_info(&blob)?;
        assert_eq!(info.memory_base, Some(0x1000), "first region base");
        assert_eq!(info.memory_size, Some(0x2000), "first region size");
        Ok(())
    }

    #[test]
    fn memory_cell_widths_and_lengths() -> TestResult {
        let memory = |addresses: &[u8], sizes: u32| {
            let mut builder = TreeBuilder::default();
            builder.begin_node("");
            builder.property("#address-cells", addresses);
            builder.property("#size-cells", &sizes.to_be_bytes());
            builder.begin_node("memory");
            builder.property("reg", &[0_u8; 16]);
            builder.end_node();
            builder.end_node();
            builder.finish()
        };
        let _control = parse_dtb_info(&memory(&2_u32.to_be_bytes(), 2))?;
        for (addresses, sizes) in [(3_u32, 1), (2, 3), (0, 1)] {
            reject(
                &memory(&addresses.to_be_bytes(), sizes),
                "unsupported cell width",
            );
        }
        reject(&memory(&[0; 8], 2), "two-cell count");
        Ok(())
    }

    fn reject(blob: &[u8], case: &str) {
        let result = parse_dtb_info(blob);
        assert!(
            matches!(result, Err(Error::InvalidDtb { .. })),
            "{case}: {result:?}"
        );
    }

    #[test]
    fn structure_requires_one_closed_root_and_an_exact_end() -> TestResult {
        let mut header = vec![0; 40];
        write_u32_be(&mut header, 0, FDT_MAGIC)?;
        write_u32_be(&mut header, 4, 40)?;
        reject(&header, "header alone");
        let root = [FDT_BEGIN_NODE, 0, FDT_END_NODE];
        let tree = |tokens: &[u32]| {
            let structure: Vec<_> = tokens.iter().flat_map(|word| word.to_be_bytes()).collect();
            assemble_dtb(&structure, &[])
        };
        let mut valid = tree(&[FDT_BEGIN_NODE, 0, FDT_END_NODE, FDT_END]);
        let _control = parse_dtb_info(&valid)?;
        valid.push(0);
        reject(&valid, "trailing buffer bytes");
        reject(&tree(&[]), "empty structure");
        reject(&tree(&root), "missing end token");
        reject(&tree(&[FDT_END_NODE, FDT_END]), "unmatched end node");
        reject(&tree(&[FDT_BEGIN_NODE, 0, FDT_END]), "unclosed node");
        reject(
            &tree(&[FDT_BEGIN_NODE, 0, FDT_END_NODE, FDT_END, FDT_NOP]),
            "token after end",
        );
        let mut double = TreeBuilder::default();
        for _ in 0..2 {
            double.begin_node("");
            double.end_node();
        }
        reject(&double.finish(), "two roots");
        let mut named = TreeBuilder::default();
        named.begin_node("bad");
        named.end_node();
        reject(&named.finish(), "nonempty root name");
        Ok(())
    }

    #[test]
    fn property_names_require_a_valid_string_table_entry() -> TestResult {
        let property = |offset, names: &[u8]| {
            let mut structure = Vec::new();
            for word in [
                FDT_BEGIN_NODE,
                0,
                FDT_PROP,
                0,
                offset,
                FDT_END_NODE,
                FDT_END,
            ] {
                push_u32_be(&mut structure, word);
            }
            assemble_dtb(&structure, names)
        };
        let _control = parse_dtb_info(&property(0, b"flag\0"))?;
        reject(&property(5, b"flag\0"), "offset outside strings");
        reject(&property(0, b"flag"), "missing terminator");
        reject(&property(0, &[0xff, 0]), "invalid UTF-8");
        reject(&property(0, &[0]), "empty property name");
        Ok(())
    }

    #[test]
    fn text_properties_require_exact_terminators() -> TestResult {
        let property = |name: &str, value: &[u8]| {
            let mut builder = TreeBuilder::default();
            builder.begin_node("");
            builder.property(name, value);
            builder.end_node();
            builder.finish()
        };
        let _model = parse_dtb_info(&property("model", b"Test Board\0"))?;
        let _list = parse_dtb_info(&property("compatible", b"test,board\0test,soc\0"))?;
        reject(&property("model", b"Test Board"), "unterminated model");
        reject(
            &property("compatible", b"test,board\0test,soc"),
            "unterminated list",
        );
        reject(
            &property("model", b"Test Board\0extra"),
            "trailing model bytes",
        );
        Ok(())
    }

    #[test]
    fn unsupported_versions_are_rejected() -> TestResult {
        let mut blob = build_valid_dtb();
        write_u32_be(&mut blob, 20, 15)?;
        assert!(
            matches!(FdtHeader::parse(&blob), Err(Error::InvalidDtb { .. })),
            "version 15 is rejected"
        );
        write_u32_be(&mut blob, 20, 18)?;
        assert!(
            matches!(FdtHeader::parse(&blob), Err(Error::InvalidDtb { .. })),
            "version 18 is rejected"
        );
        write_u32_be(&mut blob, 20, FDT_VERSION_V17)?;
        write_u32_be(&mut blob, 24, 18)?;
        assert!(
            matches!(FdtHeader::parse(&blob), Err(Error::InvalidDtb { .. })),
            "last compatible version 18 is rejected"
        );
        write_u32_be(&mut blob, 24, 15)?;
        assert!(
            matches!(FdtHeader::parse(&blob), Err(Error::InvalidDtb { .. })),
            "last compatible version 15 is rejected"
        );
        Ok(())
    }

    #[test]
    fn version_16_header_is_accepted() -> TestResult {
        let mut blob = build_valid_dtb();
        write_u32_be(&mut blob, 20, FDT_VERSION_V16)?;
        write_u32_be(&mut blob, 24, FDT_VERSION_V16)?;
        // The header ends here. Version 17 has the length of the nodes next.
        write_u32_be(&mut blob, 36, u32::MAX)?;
        let info = parse_dtb_info(&blob)?;
        assert_eq!(
            info.model.as_deref(),
            Some("Test Board"),
            "version 16 model"
        );
        Ok(())
    }

    #[test]
    fn misaligned_and_out_of_bounds_blocks_are_rejected() -> TestResult {
        let original = build_valid_dtb();
        let total = u32::try_from(original.len())?;
        let mut blob = original.clone();
        write_u32_be(&mut blob, 8, 57)?;
        assert!(
            matches!(FdtHeader::parse(&blob), Err(Error::InvalidDtb { .. })),
            "misaligned structure offset is rejected"
        );
        let mut blob = original.clone();
        write_u32_be(&mut blob, 16, 41)?;
        assert!(
            matches!(FdtHeader::parse(&blob), Err(Error::InvalidDtb { .. })),
            "misaligned reservation offset is rejected"
        );
        let mut blob = original.clone();
        write_u32_be(&mut blob, 36, 15)?;
        assert!(
            matches!(FdtHeader::parse(&blob), Err(Error::InvalidDtb { .. })),
            "misaligned structure size is rejected"
        );
        let mut blob = original.clone();
        write_u32_be(&mut blob, 12, total)?;
        write_u32_be(&mut blob, 32, 1)?;
        assert!(
            matches!(FdtHeader::parse(&blob), Err(Error::InvalidDtb { .. })),
            "strings block beyond total size is rejected"
        );
        let mut blob = original;
        write_u32_be(&mut blob, 8, 40)?;
        assert!(
            matches!(FdtHeader::parse(&blob), Err(Error::InvalidDtb { .. })),
            "overlapping structure block is rejected"
        );
        Ok(())
    }

    #[test]
    fn truncated_header_and_wrong_magic_are_rejected() -> TestResult {
        let blob = build_valid_dtb();
        let short = blob.get(..20).ok_or("short header")?;
        assert!(
            matches!(FdtHeader::parse(short), Err(Error::InvalidDtb { .. })),
            "short header is rejected"
        );
        let mut wrong = blob;
        write_u32_be(&mut wrong, 0, 0)?;
        assert!(
            matches!(FdtHeader::parse(&wrong), Err(Error::InvalidDtb { .. })),
            "wrong magic is rejected"
        );
        Ok(())
    }

    #[test]
    fn memory_reservation_requires_terminator() -> TestResult {
        let mut blob = build_valid_dtb();
        write_u64_be(&mut blob, 40, 1)?;
        write_u64_be(&mut blob, 48, 2)?;
        let result = parse_dtb_info(&blob);
        assert!(
            matches!(result, Err(Error::InvalidDtb { .. })),
            "unterminated reservation is rejected: {result:?}"
        );
        Ok(())
    }

    #[test]
    fn memory_reservation_entry_is_accepted() -> TestResult {
        let mut structure = Vec::new();
        push_u32_be(&mut structure, FDT_BEGIN_NODE);
        structure.extend_from_slice(&[0_u8; 4]);
        push_u32_be(&mut structure, FDT_END_NODE);
        push_u32_be(&mut structure, FDT_END);
        let mut rsvmap = Vec::new();
        rsvmap.extend_from_slice(&1_u64.to_be_bytes());
        rsvmap.extend_from_slice(&0x1000_u64.to_be_bytes());
        rsvmap.extend_from_slice(&[0_u8; 16]);
        let blob = assemble_tree(&structure, &[], &rsvmap);
        let info = parse_dtb_info(&blob)?;
        assert_eq!(info.address_cells, 2, "reservation entry tree parses");
        Ok(())
    }
}
