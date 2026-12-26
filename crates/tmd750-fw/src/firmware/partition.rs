//! The partitions of the flash memory.

use checked_newtype::{checked_integer_traits, forward_formats};

use super::FirmwareError;

/// Number of partitions in the flash memory.
const COUNT: u8 = 20;

/// Number of a partition as the firmware counts: from zero to 19.
///
/// [`PartitionNumber`] is the number that Linux uses, which is one higher.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PartitionId(u8);

impl PartitionId {
    /// Take a number from zero to 19.
    ///
    /// # Errors
    /// Returns [`FirmwareError::InvalidPartitionId`] for a higher number.
    pub const fn new(id: u8) -> Result<Self, FirmwareError> {
        if id >= COUNT {
            return Err(FirmwareError::InvalidPartitionId(id));
        }
        Ok(Self(id))
    }

    /// The number, from zero to 19.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(PartitionId, u8, get, FirmwareError);

/// Number of a partition as Linux counts: the `N` of `/dev/mmcblk1pN`, from one
/// to 20.
///
/// It is serialized as this number. [`PartitionId`] is the number that the
/// firmware uses, which is one lower. The two convert to each other with
/// `From`.
///
/// ```
/// use tmd750_fw::firmware::{PartitionNumber, partition_by_device_number};
///
/// let root = partition_by_device_number(PartitionNumber::new(6)?);
/// assert_eq!(root.name(), "rootfs");
/// assert_eq!(root.id().get(), 5);
/// assert_eq!(root.size_bytes(), 1 << 30);
/// # Ok::<(), tmd750_fw::firmware::FirmwareError>(())
/// ```
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(try_from = "u8", into = "u8")]
pub struct PartitionNumber(PartitionId);

impl PartitionNumber {
    /// Take a number from one to 20.
    ///
    /// # Errors
    /// Returns [`FirmwareError::InvalidPartitionNumber`] for another number.
    pub fn new(number: u8) -> Result<Self, FirmwareError> {
        let id = number
            .checked_sub(1)
            .and_then(|index| PartitionId::new(index).ok())
            .ok_or(FirmwareError::InvalidPartitionNumber(number))?;
        Ok(Self(id))
    }

    /// The number, from one to 20.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0.get() + 1
    }
}

checked_integer_traits!(PartitionNumber, u8, get, FirmwareError);
forward_formats!(PartitionNumber, get: Display);

impl From<PartitionId> for PartitionNumber {
    fn from(id: PartitionId) -> Self {
        Self(id)
    }
}

impl From<PartitionNumber> for PartitionId {
    fn from(number: PartitionNumber) -> Self {
        number.0
    }
}

/// The partition with [`BootInfo`](super::BootInfo), `data1` (`mmcblk1p10`).
pub const BOOT_INFO_PARTITION: PartitionId = PARTITION_DATA1;

/// `metadata1` (`mmcblk1p1`), with [`BootMetadata`](super::BootMetadata).
pub const PARTITION_METADATA1: PartitionId = PartitionId(0);
/// `metadata2` (`mmcblk1p2`), with [`BootMetadata`](super::BootMetadata) as
/// well.
pub const PARTITION_METADATA2: PartitionId = PartitionId(1);
/// `fip-a` (`mmcblk1p3`), the boot image of side A with TF-A, OP-TEE and
/// U-Boot.
pub const PARTITION_FIP_A: PartitionId = PartitionId(2);
/// `fip-b` (`mmcblk1p4`), the boot image of side B.
pub const PARTITION_FIP_B: PartitionId = PartitionId(3);
/// `vendorfs` (`mmcblk1p5`), the vendor filesystem.
pub const PARTITION_VENDORFS: PartitionId = PartitionId(4);
/// `rootfs` (`mmcblk1p6`), the root filesystem of side A.
pub const PARTITION_ROOTFS: PartitionId = PartitionId(5);
/// `rootfs2` (`mmcblk1p7`), the root filesystem of side B.
pub const PARTITION_ROOTFS2: PartitionId = PartitionId(6);
/// `kernel` (`mmcblk1p8`), the kernel of side A.
pub const PARTITION_KERNEL: PartitionId = PartitionId(7);
/// `kernel2` (`mmcblk1p9`), the kernel of side B.
pub const PARTITION_KERNEL2: PartitionId = PartitionId(8);
/// `data1` (`mmcblk1p10`), with [`BootInfo`](super::BootInfo).
pub const PARTITION_DATA1: PartitionId = PartitionId(9);
/// `data2` (`mmcblk1p11`), data that an update writes.
pub const PARTITION_DATA2: PartitionId = PartitionId(10);
/// `data3` (`mmcblk1p12`), data that an update writes.
pub const PARTITION_DATA3: PartitionId = PartitionId(11);
/// `data4` (`mmcblk1p13`), data.
pub const PARTITION_DATA4: PartitionId = PartitionId(12);
/// `data5` (`mmcblk1p14`), data.
pub const PARTITION_DATA5: PartitionId = PartitionId(13);
/// `data6` (`mmcblk1p15`), data.
pub const PARTITION_DATA6: PartitionId = PartitionId(14);
/// `qbbank1` (`mmcblk1p16`), the quick-boot image of side A.
pub const PARTITION_QBBANK1: PartitionId = PartitionId(15);
/// `qbbank2` (`mmcblk1p17`), the quick-boot image of side B.
pub const PARTITION_QBBANK2: PartitionId = PartitionId(16);
/// `work` (`mmcblk1p18`), the workspace of an update.
pub const PARTITION_WORK: PartitionId = PartitionId(17);
/// `work2` (`mmcblk1p19`), the overlay that keeps the changes of `/etc`.
pub const PARTITION_OVERLAY: PartitionId = PartitionId(18);
/// `reserve` (`mmcblk1p20`), reserved space.
pub const PARTITION_RESERVE: PartitionId = PartitionId(19);

/// Length of a sector in bytes.
pub const SECTOR_BYTES: u64 = 512;

/// One of the [`PARTITIONS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Partition {
    id: PartitionId,
    name: &'static str,
    start_sector: u64,
    sectors: u64,
    measured_size_bytes: Option<u64>,
}

impl Partition {
    const fn new(id: PartitionId, name: &'static str, start_sector: u64, sectors: u64) -> Self {
        Self {
            id,
            name,
            start_sector,
            sectors,
            measured_size_bytes: None,
        }
    }

    /// Number of the partition in the firmware.
    #[must_use]
    pub const fn id(self) -> PartitionId {
        self.id
    }

    /// Name in the partition table.
    #[must_use]
    pub const fn name(self) -> &'static str {
        self.name
    }

    /// First sector of [`SECTOR_BYTES`] bytes, from the start of the memory.
    #[must_use]
    pub const fn start_sector(self) -> u64 {
        self.start_sector
    }

    /// Length in sectors.
    #[must_use]
    pub const fn sectors(self) -> u64 {
        self.sectors
    }

    /// Length in bytes that the partition table gives.
    #[must_use]
    pub const fn size_bytes(self) -> u64 {
        self.sectors * SECTOR_BYTES
    }

    /// Length in bytes that the Linux of the radio gives the partition, when it
    /// is not [`Self::size_bytes`]. An image read from the radio has this
    /// length.
    ///
    /// Only `reserve` has one: 2,807,824,384 bytes instead of 2,808,069,632.
    #[must_use]
    pub const fn measured_size_bytes(self) -> Option<u64> {
        self.measured_size_bytes
    }

    /// Number of the partition in Linux.
    #[must_use]
    pub const fn device_number(self) -> PartitionNumber {
        PartitionNumber(self.id)
    }

    /// Path of the device in Linux, such as `/dev/mmcblk1p6`.
    #[must_use]
    pub fn device_path(&self) -> String {
        format!("/dev/mmcblk1p{}", self.device_number())
    }
}

/// The partitions in the flash memory (eMMC) of the operation panel, by
/// [`PartitionId`].
pub const PARTITIONS: [Partition; COUNT as usize] = [
    Partition::new(PARTITION_METADATA1, "metadata1", 1024, 1024),
    Partition::new(PARTITION_METADATA2, "metadata2", 2048, 1024),
    Partition::new(PARTITION_FIP_A, "fip-a", 3072, 43_008),
    Partition::new(PARTITION_FIP_B, "fip-b", 46_080, 43_008),
    Partition::new(PARTITION_VENDORFS, "vendorfs", 89_088, 32_768),
    Partition::new(PARTITION_ROOTFS, "rootfs", 121_856, 2_097_152),
    Partition::new(PARTITION_ROOTFS2, "rootfs2", 2_219_008, 2_097_152),
    Partition::new(PARTITION_KERNEL, "kernel", 4_316_160, 65_536),
    Partition::new(PARTITION_KERNEL2, "kernel2", 4_381_696, 65_536),
    Partition::new(PARTITION_DATA1, "data1", 4_447_232, 20_480),
    Partition::new(PARTITION_DATA2, "data2", 4_467_712, 2_048),
    Partition::new(PARTITION_DATA3, "data3", 4_469_760, 2_048),
    Partition::new(PARTITION_DATA4, "data4", 4_471_808, 2_048),
    Partition::new(PARTITION_DATA5, "data5", 4_473_856, 2_048),
    Partition::new(PARTITION_DATA6, "data6", 4_475_904, 2_048),
    Partition::new(PARTITION_QBBANK1, "qbbank1", 4_477_952, 524_288),
    Partition::new(PARTITION_QBBANK2, "qbbank2", 5_002_240, 524_288),
    Partition::new(PARTITION_WORK, "work", 5_526_528, 4_194_304),
    Partition::new(PARTITION_OVERLAY, "work2", 9_720_832, 102_400),
    Partition {
        measured_size_bytes: Some(2_807_824_384),
        ..Partition::new(PARTITION_RESERVE, "reserve", 9_823_232, 5_484_511)
    },
];

/// The partition with a firmware number.
///
/// A [`PartitionNumber`] does not compile here;
/// [`partition_by_device_number`] takes it.
///
/// ```compile_fail,E0308
/// use tmd750_fw::firmware::{PartitionNumber, partition};
/// # fn main() -> Result<(), tmd750_fw::firmware::FirmwareError> {
/// let number = PartitionNumber::new(6)?;
/// let _root = partition(number);
/// # Ok(())
/// # }
/// ```
#[must_use]
pub fn partition(id: PartitionId) -> Partition {
    let Some(&entry) = PARTITIONS.get(usize::from(id.get())) else {
        unreachable!("partition IDs are bounded by the table length")
    };
    entry
}

/// The partition with a Linux number.
#[must_use]
pub fn partition_by_device_number(number: PartitionNumber) -> Partition {
    partition(number.into())
}

/// One of the [`UPDATE_STAGES`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdateStage {
    stage: u8,
    partition_a: PartitionId,
    partition_b: PartitionId,
}

impl UpdateStage {
    const fn new(stage: u8, partition_a: PartitionId, partition_b: PartitionId) -> Self {
        Self {
            stage,
            partition_a,
            partition_b,
        }
    }

    /// Number of the stage, 0 to 5.
    #[must_use]
    pub const fn stage(self) -> u8 {
        self.stage
    }

    /// The partition written when the target is boot side A.
    #[must_use]
    pub const fn partition_a(self) -> PartitionId {
        self.partition_a
    }

    /// The partition written when the target is boot side B: the same one as
    /// for side A when both sides share the partition.
    #[must_use]
    pub const fn partition_b(self) -> PartitionId {
        self.partition_b
    }
}

/// The stages in which an update of the operation panel writes its images, in
/// this order.
///
/// An update writes the inactive boot side. The two data partitions exist once,
/// so the stages 3 and 4 write the same partition for either side.
pub const UPDATE_STAGES: [UpdateStage; 6] = [
    UpdateStage::new(0, PARTITION_FIP_A, PARTITION_FIP_B),
    UpdateStage::new(1, PARTITION_ROOTFS, PARTITION_ROOTFS2),
    UpdateStage::new(2, PARTITION_KERNEL, PARTITION_KERNEL2),
    UpdateStage::new(3, PARTITION_DATA2, PARTITION_DATA2),
    UpdateStage::new(4, PARTITION_DATA3, PARTITION_DATA3),
    UpdateStage::new(5, PARTITION_QBBANK1, PARTITION_QBBANK2),
];

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn the_partitions_follow_each_other() -> TestResult {
        let mut names = BTreeSet::new();
        let mut previous_end = 1024;
        for (index, entry) in PARTITIONS.iter().enumerate() {
            let name = entry.name();
            assert_eq!(usize::from(entry.id().get()), index, "{name}: ID");
            assert_eq!(
                entry.device_path(),
                format!("/dev/mmcblk1p{}", index + 1),
                "{name}: device"
            );
            assert!(names.insert(name), "{name} twice");
            assert!(entry.sectors() > 0, "{name} is empty");
            assert_eq!(entry.start_sector(), previous_end, "{name}: start");
            previous_end += entry.sectors();
            assert_eq!(entry.size_bytes(), entry.sectors() * 512, "{name}: size");
            assert_eq!(
                entry.measured_size_bytes(),
                (name == "reserve").then_some(2_807_824_384),
                "{name}: measured size"
            );
        }
        let [first, .., last] = PARTITIONS;
        assert_eq!(first.size_bytes(), 524_288, "size of metadata1");
        assert_eq!(last.size_bytes(), 2_808_069_632, "size of reserve");
        assert_eq!(last.device_number(), PartitionNumber::new(20)?, "reserve");
        Ok(())
    }

    #[test]
    fn both_kinds_of_number_are_checked() -> TestResult {
        for raw in 0..=u8::MAX {
            if let Some(entry) = PARTITIONS.get(usize::from(raw)) {
                let id = PartitionId::try_from(raw)?;
                assert_eq!(partition(id), *entry, "firmware ID {raw}");
                assert_eq!(u8::from(id), raw, "raw ID");
                assert_eq!(
                    PartitionNumber::from(id),
                    entry.device_number(),
                    "ID to device"
                );
            } else {
                assert_eq!(
                    PartitionId::new(raw),
                    Err(FirmwareError::InvalidPartitionId(raw)),
                    "rejected ID"
                );
            }
            if let Some(entry) = raw
                .checked_sub(1)
                .and_then(|id| PARTITIONS.get(usize::from(id)))
            {
                let number = PartitionNumber::try_from(raw)?;
                assert_eq!(partition_by_device_number(number), *entry, "device {raw}");
                assert_eq!(u8::from(number), raw, "raw device number");
                assert_eq!(PartitionId::from(number), entry.id(), "device to ID");
                assert_eq!(number.to_string(), raw.to_string(), "device suffix");
            } else {
                assert_eq!(
                    PartitionNumber::new(raw),
                    Err(FirmwareError::InvalidPartitionNumber(raw)),
                    "rejected device"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn an_update_writes_one_side_and_the_shared_data() {
        let names = UPDATE_STAGES.map(|stage| {
            let [a, b] = [stage.partition_a(), stage.partition_b()].map(partition);
            assert_eq!(a.sectors(), b.sectors(), "{} and {}", a.name(), b.name());
            (stage.stage(), a.name(), b.name())
        });
        assert_eq!(
            names,
            [
                (0, "fip-a", "fip-b"),
                (1, "rootfs", "rootfs2"),
                (2, "kernel", "kernel2"),
                (3, "data2", "data2"),
                (4, "data3", "data3"),
                (5, "qbbank1", "qbbank2"),
            ],
            "stages"
        );
    }
}
