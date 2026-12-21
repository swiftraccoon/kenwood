//! Copies of the partitions of the operation panel, for experiments.
//!
//! An [`EmmcHarness`] takes the image file of each partition and copies the
//! ones that are asked for into a work directory. [`PreparedPartitions`] tells
//! what was copied, and copies it on into the `/dev` of a [`FakeRoot`]. The
//! files that were given stay as they are, and nothing here writes to a radio.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{ErrorKind, Read, Seek as _};
use std::path::{Component, Path, PathBuf};

use durable_file::{Access, Writer};
use tmd750_fw::artifact::{ArtifactDigest, ArtifactError};
use tmd750_fw::firmware::{
    self, BOOT_INFO_LEN, BOOT_INFO_PARTITION, BootInfo, BootMetadata, METADATA_LEN,
    PARTITION_METADATA1, PARTITION_WORK, Partition, PartitionNumber, UPDATE_STAGES, UpdateStage,
};
use tmd750_fw::image::copy_into;

use crate::error::{EmuError, Result};
use crate::head::FakeRoot;

/// What [`EmmcHarness::materialize_partitions`] does without an image of the
/// partition `work` (`mmcblk1p18`). Every other partition needs one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AbsentWorkPolicy {
    /// Go on without this partition.
    #[default]
    Omit,
    /// Return [`EmuError::InvalidInput`].
    Fail,
    /// Make an image full of zeros. The file is sparse, so it takes hardly any
    /// room on the disk.
    Synthetic,
}

/// Which length an image of the partition `reserve` (`mmcblk1p20`) must have.
/// The image of every other partition must have [`Partition::size_bytes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReserveLengthPolicy {
    /// [`Partition::size_bytes`].
    #[default]
    Nominal,
    /// [`Partition::measured_size_bytes`], the length of an image that was read
    /// from a radio.
    Measured,
    /// One of the two.
    NominalOrMeasured,
}

/// Options of [`EmmcHarness::materialize_partitions`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MaterializeOptions {
    /// What to do without an image of `work`.
    pub absent_work: AbsentWorkPolicy,
    /// Which length an image of `reserve` must have.
    pub reserve_length: ReserveLengthPolicy,
}

impl MaterializeOptions {
    /// Whether an image of `partition` can have `length` bytes.
    #[must_use]
    pub const fn accepts_length(self, partition: Partition, length: u64) -> bool {
        if let Some(measured) = partition.measured_size_bytes() {
            match self.reserve_length {
                ReserveLengthPolicy::Nominal => length == partition.size_bytes(),
                ReserveLengthPolicy::Measured => length == measured,
                ReserveLengthPolicy::NominalOrMeasured => {
                    length == partition.size_bytes() || length == measured
                }
            }
        } else {
            length == partition.size_bytes()
        }
    }

    fn expected_lengths_description(self, partition: Partition) -> String {
        partition.measured_size_bytes().map_or_else(
            || format!("{} bytes", partition.size_bytes()),
            |measured| match self.reserve_length {
                ReserveLengthPolicy::Nominal => format!("{} bytes", partition.size_bytes()),
                ReserveLengthPolicy::Measured => format!("{measured} bytes"),
                ReserveLengthPolicy::NominalOrMeasured => {
                    format!("{} or {measured} bytes", partition.size_bytes())
                }
            },
        )
    }
}

/// Where a [`PreparedImage`] comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreparedOrigin {
    /// From the image file at this path.
    File(PathBuf),
    /// It is full of zeros, made by [`AbsentWorkPolicy::Synthetic`].
    Synthetic,
}

/// The image of a partition in the work directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedImage {
    partition: Partition,
    path: PathBuf,
    length: u64,
    digest: ArtifactDigest,
    origin: PreparedOrigin,
}

impl PreparedImage {
    /// The partition.
    #[must_use]
    pub const fn partition(&self) -> Partition {
        self.partition
    }

    /// Path of the file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Length in bytes.
    #[must_use]
    pub const fn length(&self) -> u64 {
        self.length
    }

    /// SHA-256 and length, read back from the written file.
    #[must_use]
    pub const fn digest(&self) -> ArtifactDigest {
        self.digest
    }

    /// Where it comes from.
    #[must_use]
    pub const fn origin(&self) -> &PreparedOrigin {
        &self.origin
    }
}

/// What [`EmmcHarness::materialize_partitions`] has copied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedPartitions {
    images: Vec<PreparedImage>,
    selected: Vec<Partition>,
    omitted: Vec<Partition>,
    policy: MaterializeOptions,
}

impl PreparedPartitions {
    /// The images, in the order in which the partitions were asked for.
    #[must_use]
    pub const fn images(&self) -> &[PreparedImage] {
        self.images.as_slice()
    }

    /// The image of `partition`, if there is one.
    #[must_use]
    pub fn image(&self, partition: Partition) -> Option<&PreparedImage> {
        self.images
            .iter()
            .find(|image| image.partition() == partition)
    }

    /// The paths of [`Self::images`].
    pub fn paths(&self) -> impl Iterator<Item = &Path> + '_ {
        self.images.iter().map(PreparedImage::path)
    }

    /// The partitions of [`Self::images`] with the lengths of the images.
    pub fn lengths(&self) -> impl Iterator<Item = (Partition, u64)> + '_ {
        self.images
            .iter()
            .map(|image| (image.partition(), image.length()))
    }

    /// Length of the image of `partition`, if there is one.
    #[must_use]
    pub fn length(&self, partition: Partition) -> Option<u64> {
        self.image(partition).map(PreparedImage::length)
    }

    /// Digest of the image of `partition`, if there is one.
    #[must_use]
    pub fn digest(&self, partition: Partition) -> Option<ArtifactDigest> {
        self.image(partition).map(PreparedImage::digest)
    }

    /// Origin of the image of `partition`, if there is one.
    #[must_use]
    pub fn origin(&self, partition: Partition) -> Option<&PreparedOrigin> {
        self.image(partition).map(PreparedImage::origin)
    }

    /// All partitions that were asked for, with or without an image.
    #[must_use]
    pub const fn selected(&self) -> &[Partition] {
        self.selected.as_slice()
    }

    /// The partitions that were left out by [`AbsentWorkPolicy::Omit`].
    #[must_use]
    pub const fn omitted(&self) -> &[Partition] {
        self.omitted.as_slice()
    }

    /// The options that were given.
    #[must_use]
    pub const fn policy(&self) -> MaterializeOptions {
        self.policy
    }

    /// The partitions whose copy has other bytes now than when it was made, in
    /// the order of [`Self::images`]. It reads every copy completely.
    ///
    /// # Errors
    ///
    /// Returns [`EmuError::MissingInput`] when a copy is gone, and
    /// [`EmuError::Io`] when one cannot be read.
    pub fn changed(&self) -> Result<Vec<Partition>> {
        let mut changed = Vec::new();
        for image in &self.images {
            if file_digest(image.path())? != image.digest() {
                changed.push(image.partition());
            }
        }
        Ok(changed)
    }

    /// Copy the images into the `/dev` of `fake_root`, which must exist.
    ///
    /// An empty file with the name of a partition, as
    /// [`FakeRoot::write_devices`] makes it, is replaced by the image. For an
    /// [omitted](Self::omitted) partition it is removed, so that the device is
    /// missing. A file that has the content of the image already stays.
    ///
    /// All images and places are checked before the first copy, and the copies
    /// get their names when all of them are complete. After a failure the fake
    /// root is put back as it was; if that fails too, its error is returned.
    ///
    /// # Errors
    /// Returns [`EmuError::MissingInput`] when an image is gone from the work
    /// directory, [`EmuError::InvalidInput`] when it was changed there or when
    /// the fake root or its `/dev` is a symbolic link or no directory,
    /// [`EmuError::Save`] when a copy cannot be saved, and [`EmuError::Io`] when
    /// another file has the name of a partition or a file operation fails.
    pub fn copy_into_fake_root(&self, fake_root: &FakeRoot) -> Result<()> {
        let root = fake_root.root();
        check_fake_root(root)?;

        let mut copies = Vec::with_capacity(self.images.len());
        for image in &self.images {
            preflight_source(image)?;
            let (destination, relative_parent) = destination_paths(root, image.partition())?;
            check_parent_dirs(root, &relative_parent)?;
            let state = preflight_destination(&destination, Some(image.digest()))?;
            if state != DestinationState::Matching {
                copies.push(PlannedCopy {
                    image,
                    destination,
                    relative_parent,
                    state,
                });
            }
        }

        let mut placeholders = Vec::with_capacity(self.omitted.len());
        for &partition in &self.omitted {
            let (destination, relative_parent) = destination_paths(root, partition)?;
            check_parent_dirs(root, &relative_parent)?;
            if preflight_destination(&destination, None)? == DestinationState::EmptyPlaceholder {
                placeholders.push(destination);
            }
        }

        let mut changes = Changes::default();
        copy_images(root, &copies, &placeholders, &mut changes).map_err(|error| changes.undo(error))
    }
}

/// An [`UpdateStage`] with the paths of its two partitions in a work directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateStagePlan {
    stage: UpdateStage,
    image_a: PathBuf,
    image_b: PathBuf,
}

impl UpdateStagePlan {
    /// Name the files of `stage` in the work directory of `harness`. They need not
    /// exist.
    #[must_use]
    pub fn from_stage(harness: &EmmcHarness, stage: UpdateStage) -> Self {
        Self {
            stage,
            image_a: harness.image_path(firmware::partition(stage.partition_a())),
            image_b: harness.image_path(firmware::partition(stage.partition_b())),
        }
    }

    /// The stage.
    #[must_use]
    pub const fn stage(&self) -> UpdateStage {
        self.stage
    }

    /// Path of the image for boot side A.
    #[must_use]
    pub fn image_a(&self) -> &Path {
        &self.image_a
    }

    /// Path of the image for boot side B. It is that of side A when both sides
    /// share the partition.
    #[must_use]
    pub fn image_b(&self) -> &Path {
        &self.image_b
    }
}

/// Copies partition images into a work directory, where an experiment can
/// change them.
///
/// ```no_run
/// use std::collections::BTreeMap;
///
/// use tmd750_emu::EmmcHarness;
/// use tmd750_emu::update::MaterializeOptions;
/// use tmd750_fw::firmware::{PARTITION_METADATA1, PartitionNumber, partition};
///
/// let images = BTreeMap::from([(PartitionNumber::new(1)?, "metadata1.img.gz".into())]);
/// let harness = EmmcHarness::new(images, "work");
/// let metadata1 = partition(PARTITION_METADATA1);
/// harness.materialize_partitions(&[metadata1], MaterializeOptions::default())?;
/// println!("{:?}", harness.read_boot_metadata()?);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmmcHarness {
    images: BTreeMap<PartitionNumber, PathBuf>,
    workdir: PathBuf,
}

impl EmmcHarness {
    /// Take the image file of each partition and a work directory.
    ///
    /// An image file can be raw or gzip-compressed, and can have any name. No
    /// file is read or created yet.
    pub fn new(images: BTreeMap<PartitionNumber, PathBuf>, workdir: impl Into<PathBuf>) -> Self {
        Self {
            images,
            workdir: workdir.into(),
        }
    }

    /// The image file of each partition, as given.
    #[must_use]
    pub const fn images(&self) -> &BTreeMap<PartitionNumber, PathBuf> {
        &self.images
    }

    /// The work directory.
    #[must_use]
    pub fn workdir(&self) -> &Path {
        &self.workdir
    }

    /// The path that the image of `partition` has in the work directory:
    /// `mmcblk1p`, the number of the partition in Linux, and `.img`.
    #[must_use]
    pub fn image_path(&self, partition: Partition) -> PathBuf {
        self.workdir
            .join(format!("mmcblk1p{}.img", partition.device_number()))
    }

    /// Copy the images of `partitions` into the work directory, uncompressed.
    ///
    /// The directory is created if it is missing. A file that is there already is
    /// never overwritten. The copies get their names when all of them are
    /// complete and have the right length. After a failure they are removed; if
    /// that fails too, its error is returned.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidInput`] for a partition that is named twice or
    /// has no image, and for an image that is no regular file or has another
    /// length than the partition. Returns [`EmuError::MissingInput`] when an
    /// image file is missing, [`EmuError::Save`] when a copy exists already or
    /// cannot be saved, and [`EmuError::Io`] when a file cannot be read or
    /// written.
    pub fn materialize_partitions(
        &self,
        partitions: &[Partition],
        options: MaterializeOptions,
    ) -> Result<PreparedPartitions> {
        let mut seen = std::collections::BTreeSet::new();
        for &partition in partitions {
            if !seen.insert(partition.id()) {
                return Err(EmuError::InvalidInput {
                    reason: format!("repeated partition {}", partition.name()),
                });
            }
        }

        durable_file::create_directories(&self.workdir, Access::Standard)?;
        let directory = std::fs::symlink_metadata(&self.workdir)
            .map_err(|error| EmuError::io(&self.workdir, error))?;
        check_directory(&self.workdir, &directory)?;

        let mut planned = Vec::with_capacity(partitions.len());
        let mut omitted = Vec::new();
        for &partition in partitions {
            let source = if let Some(image) = self.images.get(&partition.device_number()) {
                check_image_file(partition, image)?;
                PlannedSource::File(image.clone())
            } else {
                match options.absent_work {
                    AbsentWorkPolicy::Omit if partition.id() == PARTITION_WORK => {
                        omitted.push(partition);
                        continue;
                    }
                    AbsentWorkPolicy::Synthetic if partition.id() == PARTITION_WORK => {
                        PlannedSource::Synthetic
                    }
                    _ => {
                        return Err(EmuError::InvalidInput {
                            reason: format!("no image of partition {} is given", partition.name()),
                        });
                    }
                }
            };
            planned.push(PlannedImage {
                partition,
                source,
                output: Writer::create_new(self.image_path(partition), Access::Standard)?,
            });
        }

        let mut changes = Changes::default();
        let images =
            write_images(planned, options, &mut changes).map_err(|error| changes.undo(error))?;
        Ok(PreparedPartitions {
            images,
            selected: partitions.to_vec(),
            omitted,
            policy: options,
        })
    }

    /// Read the boot metadata from the copy of the partition `metadata1`.
    ///
    /// # Errors
    /// Returns [`EmuError::Io`] when the copy cannot be read, and
    /// [`EmuError::Firmware`] when [`BootMetadata::parse`] refuses its content.
    pub fn read_boot_metadata(&self) -> Result<BootMetadata> {
        let path = self.image_path(firmware::partition(PARTITION_METADATA1));
        let bytes = read_prefix(&path, METADATA_LEN)?;
        BootMetadata::parse(&bytes).map_err(EmuError::Firmware)
    }

    /// Read the boot information from the copy of the partition `data1`.
    ///
    /// # Errors
    /// Returns [`EmuError::Io`] when the copy cannot be read, and
    /// [`EmuError::Firmware`] when [`BootInfo::parse`] refuses its content.
    pub fn read_boot_info(&self) -> Result<BootInfo> {
        let path = self.image_path(firmware::partition(BOOT_INFO_PARTITION));
        let bytes = read_prefix(&path, BOOT_INFO_LEN)?;
        BootInfo::parse(&bytes).map_err(EmuError::Firmware)
    }

    /// The stages of a firmware update, in their order, with the files in the work
    /// directory that they are about. The files need not exist.
    #[must_use]
    pub fn update_plan(&self) -> [UpdateStagePlan; UPDATE_STAGES.len()] {
        UPDATE_STAGES.map(|stage| UpdateStagePlan::from_stage(self, stage))
    }
}

enum PlannedSource {
    File(PathBuf),
    Synthetic,
}

/// An image to write to the work directory.
struct PlannedImage {
    partition: Partition,
    source: PlannedSource,
    output: Writer,
}

impl PlannedImage {
    /// Write the image, and check what was written.
    fn write(self, options: MaterializeOptions) -> Result<(Writer, PreparedImage)> {
        let Self {
            partition,
            source,
            mut output,
        } = self;
        let (length, origin) = match source {
            PlannedSource::File(image) => {
                let length = copy_into(&image, &mut output, partition.size_bytes())
                    .map_err(|error| map_image_error(error, output.path()))?;
                if !options.accepts_length(partition, length) {
                    return Err(EmuError::InvalidInput {
                        reason: format!(
                            "partition {} image length {length} does not match expected {}",
                            partition.name(),
                            options.expected_lengths_description(partition)
                        ),
                    });
                }
                (length, PreparedOrigin::File(image))
            }
            PlannedSource::Synthetic => {
                let length = partition.size_bytes();
                output
                    .file()
                    .set_len(length)
                    .map_err(|error| EmuError::io(output.path(), error))?;
                (length, PreparedOrigin::Synthetic)
            }
        };
        let digest = written_digest(&output)?;
        if digest.length != length {
            return Err(EmuError::InvalidInput {
                reason: format!(
                    "partition {} written length {} differs from expected {length}",
                    partition.name(),
                    digest.length
                ),
            });
        }
        let prepared = PreparedImage {
            partition,
            path: output.path().to_owned(),
            length,
            digest,
            origin,
        };
        Ok((output, prepared))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DestinationState {
    Absent,
    EmptyPlaceholder,
    Matching,
}

/// An image to copy to a destination in a fake root.
struct PlannedCopy<'a> {
    image: &'a PreparedImage,
    destination: PathBuf,
    /// The directory of the destination, below the fake root.
    relative_parent: PathBuf,
    state: DestinationState,
}

impl PlannedCopy<'_> {
    /// Copy the image, and check the copy.
    fn write(&self) -> Result<Writer> {
        let output = match self.state {
            DestinationState::EmptyPlaceholder => {
                Writer::replace(&self.destination, Access::Standard)?
            }
            DestinationState::Absent | DestinationState::Matching => {
                Writer::create_new(&self.destination, Access::Standard)?
            }
        };
        let source = self.image.path();
        let mut source_file = File::open(source).map_err(|error| {
            if error.kind() == ErrorKind::NotFound {
                EmuError::MissingInput {
                    path: source.to_path_buf(),
                }
            } else {
                EmuError::io(source, error)
            }
        })?;
        let copied = std::io::copy(&mut source_file, &mut output.file())
            .map_err(|error| EmuError::io(&self.destination, error))?;
        let partition = self.image.partition();
        if copied != self.image.length() {
            return Err(EmuError::InvalidInput {
                reason: format!(
                    "copy of partition {} produced {copied} bytes, expected {}",
                    partition.name(),
                    self.image.length()
                ),
            });
        }
        let digest = written_digest(&output)?;
        if digest != self.image.digest() {
            return Err(EmuError::InvalidInput {
                reason: format!(
                    "copy of partition {} has {digest}, expected {}",
                    partition.name(),
                    self.image.digest()
                ),
            });
        }
        Ok(output)
    }
}

/// A change to a work directory or a fake root.
enum Change {
    /// The file is new.
    Created(PathBuf),
    /// The directory is new.
    CreatedDirectory(PathBuf),
    /// The file has the name of an empty placeholder.
    ReplacedPlaceholder(PathBuf),
    /// The empty placeholder is gone.
    RemovedPlaceholder(PathBuf),
}

impl Change {
    fn undo(self) -> Result<()> {
        match self {
            Self::Created(path) => match durable_file::remove_file(path) {
                Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
                _ => Ok(()),
            },
            Self::CreatedDirectory(path) => match std::fs::remove_dir(&path) {
                Err(error) if error.kind() != ErrorKind::NotFound => Err(EmuError::io(path, error)),
                _ => Ok(()),
            },
            Self::ReplacedPlaceholder(path) => {
                Ok(durable_file::replace(path, [], Access::Standard)?)
            }
            Self::RemovedPlaceholder(path) => {
                Ok(durable_file::create_new(path, [], Access::Standard)?)
            }
        }
    }
}

/// The changes that were made so far, first to last.
#[derive(Default)]
struct Changes(Vec<Change>);

impl Changes {
    /// Give a complete image its name.
    fn publish(&mut self, image: Writer) -> Result<()> {
        let path = image.path().to_owned();
        self.note(image.finish(), Change::Created(path))
    }

    /// Give a complete image the name of an empty placeholder.
    fn replace_placeholder(&mut self, image: Writer) -> Result<()> {
        let path = image.path().to_owned();
        if !placeholder_exists(&path)? {
            return self.publish(image);
        }
        self.note(image.finish(), Change::ReplacedPlaceholder(path))
    }

    fn remove_placeholder(&mut self, path: &Path) -> Result<()> {
        if !placeholder_exists(path)? {
            return Ok(());
        }
        self.note(
            durable_file::remove_file(path),
            Change::RemovedPlaceholder(path.to_owned()),
        )
    }

    /// Record the change unless it failed before it took effect.
    fn note(
        &mut self,
        result: std::result::Result<(), durable_file::Error>,
        change: Change,
    ) -> Result<()> {
        if result
            .as_ref()
            .map_or_else(durable_file::Error::took_effect, |()| true)
        {
            self.0.push(change);
        }
        Ok(result?)
    }

    /// Undo the changes after `error`, last to first. Returns the first error
    /// of the undoing if there is one, and `error` otherwise.
    fn undo(self, error: EmuError) -> EmuError {
        let mut failure = None;
        for change in self.0.into_iter().rev() {
            if let Err(error) = change.undo() {
                let _first = failure.get_or_insert(error);
            }
        }
        failure.unwrap_or(error)
    }
}

/// Write all images, then give them their names in the work directory.
fn write_images(
    planned: Vec<PlannedImage>,
    options: MaterializeOptions,
    changes: &mut Changes,
) -> Result<Vec<PreparedImage>> {
    let written = planned
        .into_iter()
        .map(|image| image.write(options))
        .collect::<Result<Vec<_>>>()?;
    let mut images = Vec::with_capacity(written.len());
    for (output, image) in written {
        changes.publish(output)?;
        images.push(image);
    }
    Ok(images)
}

/// Copy all images into the fake root, then publish the copies.
fn copy_images(
    root: &Path,
    copies: &[PlannedCopy<'_>],
    placeholders: &[PathBuf],
    changes: &mut Changes,
) -> Result<()> {
    for copy in copies {
        ensure_parent_dirs(root, &copy.relative_parent, changes)?;
    }
    let written = copies
        .iter()
        .map(PlannedCopy::write)
        .collect::<Result<Vec<_>>>()?;
    publish_copies(copies, written, placeholders, changes)
}

/// Give the complete copies their names, and remove the placeholders of the
/// omitted partitions.
fn publish_copies(
    copies: &[PlannedCopy<'_>],
    written: Vec<Writer>,
    placeholders: &[PathBuf],
    changes: &mut Changes,
) -> Result<()> {
    for (copy, output) in copies.iter().zip(written) {
        if copy.state == DestinationState::EmptyPlaceholder {
            changes.replace_placeholder(output)?;
        } else {
            changes.publish(output)?;
        }
    }
    for placeholder in placeholders {
        changes.remove_placeholder(placeholder)?;
    }
    Ok(())
}

/// Length and digest of what was written to `image` so far.
fn written_digest(image: &Writer) -> Result<ArtifactDigest> {
    let mut file = image.file();
    file.rewind()
        .and_then(|()| ArtifactDigest::of_reader(file))
        .map_err(|error| EmuError::io(image.path(), error))
}

fn file_digest(path: &Path) -> Result<ArtifactDigest> {
    ArtifactDigest::of_file(path).map_err(|error| match error {
        ArtifactError::MissingFile(path) => EmuError::MissingInput { path },
        ArtifactError::Io(error) => error.into(),
        other => EmuError::InvalidInput {
            reason: format!("cannot digest {}: {other}", path.display()),
        },
    })
}

fn map_image_error(error: tmd750_fw::Error, output: &Path) -> EmuError {
    match error {
        tmd750_fw::Error::Io(error) => error.into(),
        tmd750_fw::Error::Stream(source) => EmuError::io(output, source),
        tmd750_fw::Error::InvalidInput { reason } => EmuError::InvalidInput { reason },
        other => EmuError::Image(other),
    }
}

/// Check that the image given for a partition is a file. A link to a file will
/// do, because only a copy is used.
fn check_image_file(partition: Partition, path: &Path) -> Result<()> {
    match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(()),
        Ok(_) => Err(EmuError::InvalidInput {
            reason: format!(
                "the image of partition {}, {}, is not a regular file",
                partition.name(),
                path.display()
            ),
        }),
        Err(error) if error.kind() == ErrorKind::NotFound => Err(EmuError::MissingInput {
            path: path.to_path_buf(),
        }),
        Err(error) => Err(EmuError::io(path, error)),
    }
}

fn check_fake_root(root: &Path) -> Result<()> {
    let metadata = std::fs::symlink_metadata(root).map_err(|error| EmuError::io(root, error))?;
    if metadata.file_type().is_symlink() {
        return Err(EmuError::InvalidInput {
            reason: format!("fake root {} is a symlink", root.display()),
        });
    }
    if !metadata.is_dir() {
        return Err(EmuError::InvalidInput {
            reason: format!("fake root {} is not a directory", root.display()),
        });
    }
    Ok(())
}

fn check_directory(path: &Path, metadata: &std::fs::Metadata) -> Result<()> {
    if metadata.file_type().is_symlink() {
        return Err(EmuError::InvalidInput {
            reason: format!("directory {} is a symlink", path.display()),
        });
    }
    if !metadata.is_dir() {
        return Err(EmuError::InvalidInput {
            reason: format!("{} is not a directory", path.display()),
        });
    }
    Ok(())
}

fn check_parent_dirs(root: &Path, relative_parent: &Path) -> Result<()> {
    let mut current = root.to_path_buf();
    for component in relative_parent.components() {
        match component {
            Component::Normal(part) => {
                current.push(part);
                match std::fs::symlink_metadata(&current) {
                    Ok(metadata) => check_directory(&current, &metadata)?,
                    Err(error) if error.kind() == ErrorKind::NotFound => break,
                    Err(error) => return Err(EmuError::io(&current, error)),
                }
            }
            Component::CurDir => {}
            _ => {
                return Err(EmuError::InvalidInput {
                    reason: format!(
                        "fake root parent {} is not relative",
                        relative_parent.display()
                    ),
                });
            }
        }
    }
    Ok(())
}

fn ensure_parent_dirs(root: &Path, relative_parent: &Path, changes: &mut Changes) -> Result<()> {
    let mut current = root.to_path_buf();
    for component in relative_parent.components() {
        match component {
            Component::Normal(part) => {
                current.push(part);
                match std::fs::symlink_metadata(&current) {
                    Ok(metadata) => check_directory(&current, &metadata)?,
                    Err(error) if error.kind() == ErrorKind::NotFound => {
                        match std::fs::create_dir(&current) {
                            Ok(()) => changes.0.push(Change::CreatedDirectory(current.clone())),
                            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                                let metadata = std::fs::symlink_metadata(&current)
                                    .map_err(|error| EmuError::io(&current, error))?;
                                check_directory(&current, &metadata)?;
                            }
                            Err(error) => return Err(EmuError::io(&current, error)),
                        }
                    }
                    Err(error) => return Err(EmuError::io(&current, error)),
                }
            }
            Component::CurDir => {}
            _ => {
                return Err(EmuError::InvalidInput {
                    reason: format!(
                        "fake root parent {} is not relative",
                        relative_parent.display()
                    ),
                });
            }
        }
    }
    Ok(())
}

fn destination_paths(root: &Path, partition: Partition) -> Result<(PathBuf, PathBuf)> {
    let device_path = partition.device_path();
    let relative = Path::new(device_path.trim_start_matches('/'));
    let parent = relative.parent().ok_or_else(|| EmuError::InvalidInput {
        reason: format!(
            "partition {} device path has no parent directory",
            partition.name()
        ),
    })?;
    Ok((root.join(relative), parent.to_path_buf()))
}

fn preflight_source(image: &PreparedImage) -> Result<()> {
    let source = image.path();
    let metadata = match std::fs::symlink_metadata(source) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Err(EmuError::MissingInput {
                path: source.to_path_buf(),
            });
        }
        Err(error) => return Err(EmuError::io(source, error)),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(EmuError::InvalidInput {
            reason: format!(
                "partition {} image {} is not a regular file",
                image.partition().name(),
                source.display()
            ),
        });
    }
    if metadata.len() != image.length() {
        return Err(EmuError::InvalidInput {
            reason: format!(
                "partition {} image {} has length {}, expected {}",
                image.partition().name(),
                source.display(),
                metadata.len(),
                image.length()
            ),
        });
    }
    let digest = file_digest(source)?;
    if digest != image.digest() {
        return Err(EmuError::InvalidInput {
            reason: format!(
                "partition {} image {} changed since preparation",
                image.partition().name(),
                source.display()
            ),
        });
    }
    Ok(())
}

fn preflight_destination(
    destination: &Path,
    expected: Option<ArtifactDigest>,
) -> Result<DestinationState> {
    match std::fs::symlink_metadata(destination) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_file() {
                return Err(destination_exists(destination));
            }
            if metadata.len() == 0 {
                return Ok(DestinationState::EmptyPlaceholder);
            }
            let Some(expected) = expected else {
                return Err(destination_exists(destination));
            };
            let actual = file_digest(destination)?;
            if actual == expected {
                Ok(DestinationState::Matching)
            } else {
                Err(destination_exists(destination))
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(DestinationState::Absent),
        Err(error) => Err(EmuError::io(destination, error)),
    }
}

/// Whether the empty placeholder is still there. Something else with its name
/// is an error.
fn placeholder_exists(destination: &Path) -> Result<bool> {
    Ok(preflight_destination(destination, None)? == DestinationState::EmptyPlaceholder)
}

fn destination_exists(path: &Path) -> EmuError {
    EmuError::io(
        path,
        std::io::Error::new(ErrorKind::AlreadyExists, "destination already exists"),
    )
}

fn read_prefix(path: &Path, length: usize) -> Result<Vec<u8>> {
    let mut file = File::open(path).map_err(|error| EmuError::io(path, error))?;
    let mut buffer = vec![0_u8; length];
    file.read_exact(&mut buffer)
        .map_err(|error| EmuError::io(path, error))?;
    Ok(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::GzEncoder;
    use tmd750_fw::firmware::{PARTITION_METADATA2, PARTITION_RESERVE, PARTITIONS};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    struct TempDir {
        path: PathBuf,
        _directory: tempfile::TempDir,
    }

    impl TempDir {
        fn new(label: &str) -> std::io::Result<Self> {
            let directory = tempfile::Builder::new().prefix(label).tempdir()?;
            Ok(Self {
                path: directory.path().to_owned(),
                _directory: directory,
            })
        }
    }

    /// Write a compressed image of each partition, under a name that says
    /// nothing about the partition.
    fn write_images(
        directory: &Path,
        contents: &[(Partition, &[u8])],
    ) -> std::io::Result<BTreeMap<PartitionNumber, PathBuf>> {
        let mut images = BTreeMap::new();
        for (index, (partition, data)) in contents.iter().enumerate() {
            let path = directory.join(format!("image-{index}"));
            let mut encoder = GzEncoder::new(File::create(&path)?, Compression::default());
            encoder.write_all(data)?;
            drop(encoder.finish()?);
            let _none = images.insert(partition.device_number(), path);
        }
        Ok(images)
    }

    #[test]
    fn materialize_rejects_inconsistent_length_before_publication() -> TestResult {
        let first = firmware::partition(PARTITION_METADATA1);
        let second = firmware::partition(PARTITION_METADATA2);
        let zeros = vec![0_u8; usize::try_from(first.size_bytes())?];
        let longer = vec![0_u8; usize::try_from(second.size_bytes())? + 1];
        // A longer image is not copied to its end.
        for (contents, reason) in [
            (b"short".as_slice(), "does not match expected"),
            (longer.as_slice(), "image exceeds"),
        ] {
            let temp = TempDir::new("length")?;
            let images = write_images(&temp.path, &[(first, &zeros), (second, contents)])?;
            let work = temp.path.join("work");
            let harness = EmmcHarness::new(images, &work);
            let result =
                harness.materialize_partitions(&[first, second], MaterializeOptions::default());
            assert!(
                matches!(&result, Err(EmuError::InvalidInput { reason: found })
                    if found.contains(reason)),
                "{reason}: {result:?}"
            );
            assert_eq!(
                std::fs::read_dir(&work)?.count(),
                0,
                "neither an image nor a temporary file is left"
            );
        }
        Ok(())
    }

    #[test]
    fn a_failed_file_operation_names_its_file() -> TestResult {
        let temp = TempDir::new("failed")?;
        let partition = firmware::partition(PARTITION_METADATA1);
        let zeros = vec![0_u8; usize::try_from(partition.size_bytes())?];
        let images = write_images(&temp.path, &[(partition, &zeros)])?;
        let given = images.values().next().cloned().ok_or("missing image")?;
        // Without its end, the image does not decompress.
        File::options().write(true).open(&given)?.set_len(20)?;
        let harness = EmmcHarness::new(images, temp.path.join("work"));
        let result = harness.materialize_partitions(&[partition], MaterializeOptions::default());
        assert!(
            matches!(&result, Err(EmuError::Io(error)) if error.path == given),
            "given image: {result:?}"
        );
        let staged = temp.path.join("staged");
        let full = tmd750_fw::Error::Stream(ErrorKind::StorageFull.into());
        let error = map_image_error(full, &staged);
        assert!(
            matches!(&error, EmuError::Io(error) if error.path == staged),
            "staged copy: {error:?}"
        );
        let missing = file_digest(&staged);
        assert!(
            matches!(&missing, Err(EmuError::MissingInput { path }) if *path == staged),
            "missing file: {missing:?}"
        );
        Ok(())
    }

    #[test]
    fn a_changed_copy_is_found() -> TestResult {
        let temp = TempDir::new("changed")?;
        let partitions = [PARTITION_METADATA1, PARTITION_METADATA2].map(firmware::partition);
        let [first, second] = partitions;
        let zeros = vec![0_u8; usize::try_from(first.size_bytes())?];
        let images = write_images(&temp.path, &[(first, &zeros), (second, &zeros)])?;
        let harness = EmmcHarness::new(images, temp.path.join("work"));
        let prepared =
            harness.materialize_partitions(&partitions, MaterializeOptions::default())?;
        assert!(prepared.changed()?.is_empty(), "right after the copy");
        let copy = harness.image_path(second);
        File::options().write(true).open(copy)?.write_all(b"x")?;
        assert_eq!(prepared.changed()?, [second], "one changed byte");
        Ok(())
    }

    #[test]
    fn materialize_writes_independent_copies() -> TestResult {
        let temp = TempDir::new("copy")?;
        let partition = firmware::partition(PARTITION_METADATA1);
        let length = usize::try_from(partition.size_bytes())?;
        let mut data = vec![0_u8; length];
        if let Some(first) = data.first_mut() {
            *first = 0x5a;
        }
        let images = write_images(&temp.path, &[(partition, &data)])?;
        let given = images
            .get(&partition.device_number())
            .cloned()
            .ok_or("missing image")?;
        let first_work = temp.path.join("work-a");
        let second_work = temp.path.join("work-b");
        let first_harness = EmmcHarness::new(images.clone(), &first_work);
        let second_harness = EmmcHarness::new(images, &second_work);
        let first_prepared =
            first_harness.materialize_partitions(&[partition], MaterializeOptions::default())?;
        let second_prepared =
            second_harness.materialize_partitions(&[partition], MaterializeOptions::default())?;
        assert_eq!(
            first_prepared.selected(),
            [partition].as_slice(),
            "selected partition is recorded"
        );
        assert!(first_prepared.omitted().is_empty(), "no omitted partitions");
        assert_eq!(
            first_prepared.policy(),
            MaterializeOptions::default(),
            "policy is recorded"
        );
        let expected_digest = ArtifactDigest::of_bytes(&data);
        let expected_origin = PreparedOrigin::File(given);
        let first_image = first_prepared
            .images()
            .first()
            .ok_or("missing first output")?;
        assert_eq!(
            first_image.length(),
            partition.size_bytes(),
            "prepared length"
        );
        assert_eq!(first_image.digest(), expected_digest, "prepared digest");
        assert_eq!(first_image.origin(), &expected_origin, "prepared origin");
        assert_eq!(
            first_prepared.length(partition),
            Some(partition.size_bytes()),
            "length lookup"
        );
        assert_eq!(
            first_prepared.digest(partition),
            Some(expected_digest),
            "digest lookup"
        );
        assert_eq!(
            first_prepared.origin(partition),
            Some(&expected_origin),
            "origin lookup"
        );
        let expected_path = first_harness.image_path(partition);
        assert_eq!(
            first_prepared.image(partition).map(PreparedImage::path),
            Some(expected_path.as_path()),
            "image lookup"
        );
        assert_eq!(
            first_prepared.lengths().collect::<Vec<_>>(),
            vec![(partition, partition.size_bytes())],
            "lengths iterator"
        );
        let first_path = first_image.path().to_path_buf();
        let second_image = second_prepared
            .images()
            .first()
            .ok_or("missing second output")?;
        let second_path = second_image.path().to_path_buf();
        let mut first_bytes = std::fs::read(&first_path)?;
        if let Some(first) = first_bytes.first_mut() {
            *first = 0x00;
        }
        std::fs::write(&first_path, &first_bytes)?;
        let second_bytes = std::fs::read(&second_path)?;
        assert_eq!(
            second_bytes.first().copied(),
            Some(0x5a),
            "second copy is independent"
        );
        assert_eq!(second_bytes.len(), length, "second copy length");
        Ok(())
    }

    #[test]
    fn materialize_refuses_existing_destination() -> TestResult {
        let temp = TempDir::new("existing")?;
        let partition = firmware::partition(PARTITION_METADATA1);
        let zeros = vec![0_u8; usize::try_from(partition.size_bytes())?];
        let images = write_images(&temp.path, &[(partition, &zeros)])?;
        let work = temp.path.join("work");
        std::fs::create_dir_all(&work)?;
        let destination = work.join("mmcblk1p1.img");
        std::fs::write(&destination, b"keep")?;
        let harness = EmmcHarness::new(images, &work);
        let result = harness.materialize_partitions(&[partition], MaterializeOptions::default());
        assert!(
            matches!(result, Err(EmuError::Save(_))),
            "existing destination is rejected: {result:?}"
        );
        assert_eq!(
            std::fs::read(&destination)?,
            b"keep".to_vec(),
            "existing content is preserved"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn materialize_does_not_follow_symlink_destination() -> TestResult {
        use std::os::unix::fs::symlink;

        let temp = TempDir::new("symlink")?;
        let partition = firmware::partition(PARTITION_METADATA1);
        let zeros = vec![0_u8; usize::try_from(partition.size_bytes())?];
        let images = write_images(&temp.path, &[(partition, &zeros)])?;
        let work = temp.path.join("work");
        std::fs::create_dir_all(&work)?;
        let target = temp.path.join("target.img");
        std::fs::write(&target, b"target")?;
        let destination = work.join("mmcblk1p1.img");
        symlink(&target, &destination)?;
        let harness = EmmcHarness::new(images, &work);
        let result = harness.materialize_partitions(&[partition], MaterializeOptions::default());
        assert!(
            matches!(result, Err(EmuError::Save(_))),
            "symlink destination is rejected: {result:?}"
        );
        assert_eq!(
            std::fs::read(&target)?,
            b"target".to_vec(),
            "symlink target is unchanged"
        );
        assert!(
            std::fs::symlink_metadata(&destination)?
                .file_type()
                .is_symlink(),
            "symlink remains"
        );
        Ok(())
    }

    #[test]
    fn an_image_longer_than_its_partition_is_rejected() -> TestResult {
        let temp = TempDir::new("overlong")?;
        let partition = firmware::partition(PARTITION_METADATA1);
        let zeros = vec![0_u8; usize::try_from(partition.size_bytes())? + 1];
        let images = write_images(&temp.path, &[(partition, &zeros)])?;
        let work = temp.path.join("work");
        let harness = EmmcHarness::new(images, &work);
        let result = harness.materialize_partitions(&[partition], MaterializeOptions::default());
        assert!(
            matches!(result, Err(EmuError::InvalidInput { .. })),
            "one byte too many: {result:?}"
        );
        assert_eq!(
            std::fs::read_dir(&work)?.count(),
            0,
            "temporary files are removed"
        );
        Ok(())
    }

    #[test]
    fn a_raw_image_is_copied_as_it_is() -> TestResult {
        let temp = TempDir::new("raw")?;
        let partition = firmware::partition(PARTITION_METADATA1);
        let data = vec![0x66_u8; usize::try_from(partition.size_bytes())?];
        let given = temp.path.join("anything");
        std::fs::write(&given, &data)?;
        let harness = EmmcHarness::new(
            BTreeMap::from([(partition.device_number(), given.clone())]),
            temp.path.join("work"),
        );
        let prepared =
            harness.materialize_partitions(&[partition], MaterializeOptions::default())?;
        assert_eq!(
            std::fs::read(harness.image_path(partition))?,
            data,
            "copied bytes"
        );
        assert_eq!(
            prepared.origin(partition),
            Some(&PreparedOrigin::File(given)),
            "the file it comes from"
        );
        Ok(())
    }

    #[test]
    fn every_partition_but_work_needs_an_image() -> TestResult {
        let temp = TempDir::new("no-image")?;
        let harness = EmmcHarness::new(BTreeMap::new(), temp.path.join("work"));
        for partition in PARTITIONS {
            for absent_work in [AbsentWorkPolicy::Omit, AbsentWorkPolicy::Synthetic] {
                if partition.id() == PARTITION_WORK {
                    continue;
                }
                let result = harness.materialize_partitions(
                    &[partition],
                    MaterializeOptions {
                        absent_work,
                        ..MaterializeOptions::default()
                    },
                );
                assert!(
                    matches!(&result, Err(EmuError::InvalidInput { reason })
                        if reason.contains(partition.name())),
                    "{absent_work:?} says which image is missing: {result:?}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn a_given_image_must_be_a_file() -> TestResult {
        let temp = TempDir::new("no-file")?;
        for id in [PARTITION_METADATA1, PARTITION_WORK] {
            let partition = firmware::partition(id);
            let absent = temp.path.join("absent");
            let harness = |path: &Path| {
                EmmcHarness::new(
                    BTreeMap::from([(partition.device_number(), path.to_path_buf())]),
                    temp.path.join("work"),
                )
                .materialize_partitions(&[partition], MaterializeOptions::default())
            };
            let missing = harness(&absent);
            assert!(
                matches!(&missing, Err(EmuError::MissingInput { path }) if *path == absent),
                "the path of the absent image: {missing:?}"
            );
            let directory = harness(&temp.path);
            assert!(
                matches!(directory, Err(EmuError::InvalidInput { .. })),
                "a directory is no image: {directory:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn absent_work_partition_policies() -> TestResult {
        let temp = TempDir::new("work")?;
        let work_partition = firmware::partition(PARTITION_WORK);
        let omit_harness = EmmcHarness::new(BTreeMap::new(), temp.path.join("omit"));
        let omitted = omit_harness.materialize_partitions(
            &[work_partition],
            MaterializeOptions {
                absent_work: AbsentWorkPolicy::Omit,
                ..MaterializeOptions::default()
            },
        )?;
        assert!(
            omitted.images().is_empty(),
            "omitted work partition has no image"
        );
        assert_eq!(
            omitted.selected(),
            [work_partition].as_slice(),
            "selected work partition is recorded"
        );
        assert_eq!(
            omitted.omitted(),
            [work_partition].as_slice(),
            "omitted work partition is recorded"
        );
        assert_eq!(
            omitted.policy().absent_work,
            AbsentWorkPolicy::Omit,
            "omission policy is recorded"
        );
        assert!(
            !omit_harness.image_path(work_partition).exists(),
            "omitted work image is absent"
        );
        let fail_harness = EmmcHarness::new(BTreeMap::new(), temp.path.join("fail"));
        let failed = fail_harness.materialize_partitions(
            &[work_partition],
            MaterializeOptions {
                absent_work: AbsentWorkPolicy::Fail,
                ..MaterializeOptions::default()
            },
        );
        assert!(
            matches!(failed, Err(EmuError::InvalidInput { .. })),
            "fail policy asks for an image: {failed:?}"
        );
        let synthetic_harness = EmmcHarness::new(BTreeMap::new(), temp.path.join("synthetic"));
        let synthetic = synthetic_harness.materialize_partitions(
            &[work_partition],
            MaterializeOptions {
                absent_work: AbsentWorkPolicy::Synthetic,
                ..MaterializeOptions::default()
            },
        )?;
        let image = synthetic
            .images()
            .first()
            .ok_or("missing synthetic output")?;
        assert_eq!(
            image.length(),
            work_partition.size_bytes(),
            "synthetic work image has nominal length"
        );
        assert_eq!(
            image.origin(),
            &PreparedOrigin::Synthetic,
            "synthetic origin is recorded"
        );
        assert_eq!(
            image.digest().length,
            work_partition.size_bytes(),
            "synthetic digest length"
        );
        let expected_path = synthetic_harness.image_path(work_partition);
        assert_eq!(
            image.path(),
            expected_path.as_path(),
            "synthetic image path"
        );
        let mut prefix = [1_u8; 4];
        let mut file = File::open(image.path())?;
        file.read_exact(&mut prefix)?;
        assert_eq!(prefix, [0_u8; 4], "synthetic work image is zero-filled");
        Ok(())
    }

    #[test]
    fn omitted_work_partition_removes_placeholder() -> TestResult {
        let temp = TempDir::new("omitted-placeholder")?;
        let work_partition = firmware::partition(PARTITION_WORK);
        let work = temp.path.join("work");
        let harness = EmmcHarness::new(BTreeMap::new(), &work);
        let prepared = harness.materialize_partitions(
            &[work_partition],
            MaterializeOptions {
                absent_work: AbsentWorkPolicy::Omit,
                ..MaterializeOptions::default()
            },
        )?;
        let fake_root = FakeRoot::new(temp.path.join("root"));
        fake_root.create()?;
        fake_root.write_devices()?;
        let destination = fake_root
            .root()
            .join(work_partition.device_path().trim_start_matches('/'));
        assert!(destination.exists(), "placeholder exists before copy");
        prepared.copy_into_fake_root(&fake_root)?;
        assert!(!destination.exists(), "omitted work placeholder is removed");
        Ok(())
    }

    #[test]
    fn reserve_length_policy_accepts_measured_and_nominal() -> TestResult {
        let reserve = firmware::partition(PARTITION_RESERVE);
        let measured_len = reserve
            .measured_size_bytes()
            .ok_or("missing reserve measurement")?;
        assert_eq!(
            reserve.size_bytes(),
            2_808_069_632,
            "reserve nominal length"
        );
        assert_eq!(measured_len, 2_807_824_384, "reserve measured length");
        let nominal = MaterializeOptions {
            reserve_length: ReserveLengthPolicy::Nominal,
            ..MaterializeOptions::default()
        };
        let measured = MaterializeOptions {
            reserve_length: ReserveLengthPolicy::Measured,
            ..MaterializeOptions::default()
        };
        let either = MaterializeOptions {
            reserve_length: ReserveLengthPolicy::NominalOrMeasured,
            ..MaterializeOptions::default()
        };
        assert!(
            nominal.accepts_length(reserve, reserve.size_bytes()),
            "nominal policy accepts nominal length"
        );
        assert!(
            !nominal.accepts_length(reserve, measured_len),
            "nominal policy rejects measured length"
        );
        assert!(
            measured.accepts_length(reserve, measured_len),
            "measured policy accepts measured length"
        );
        assert!(
            !measured.accepts_length(reserve, reserve.size_bytes()),
            "measured policy rejects nominal length"
        );
        assert!(
            either.accepts_length(reserve, reserve.size_bytes()),
            "either policy accepts nominal length"
        );
        assert!(
            either.accepts_length(reserve, measured_len),
            "either policy accepts measured length"
        );
        assert!(
            !either.accepts_length(reserve, reserve.size_bytes().saturating_sub(1)),
            "either policy rejects other lengths"
        );
        Ok(())
    }

    #[test]
    fn nominal_table_lengths_are_accepted() -> TestResult {
        let options = MaterializeOptions::default();
        for partition in PARTITIONS {
            let id = firmware::PartitionId::new(partition.id().get())?;
            assert_eq!(firmware::partition(id), partition, "table lookup");
            assert!(
                options.accepts_length(partition, partition.size_bytes()),
                "nominal length accepted for {}",
                partition.name()
            );
            assert!(
                !options.accepts_length(partition, partition.size_bytes().saturating_sub(1)),
                "short length rejected for {}",
                partition.name()
            );
        }
        Ok(())
    }

    #[test]
    fn selected_metadata_ignores_stale_work_image() -> TestResult {
        let temp = TempDir::new("stale-work")?;
        let metadata = firmware::partition(PARTITION_METADATA1);
        let work_partition = firmware::partition(PARTITION_WORK);
        let zeros = vec![0_u8; usize::try_from(metadata.size_bytes())?];
        let images = write_images(&temp.path, &[(metadata, &zeros)])?;
        let work = temp.path.join("work");
        let harness = EmmcHarness::new(images, &work);
        let prepared =
            harness.materialize_partitions(&[metadata], MaterializeOptions::default())?;
        assert_eq!(
            prepared.selected(),
            [metadata].as_slice(),
            "selected metadata only"
        );
        assert_eq!(prepared.images().len(), 1, "one prepared image");
        assert!(prepared.omitted().is_empty(), "no omitted partitions");
        let stale = harness.image_path(work_partition);
        std::fs::write(&stale, b"stale")?;
        let fake_root = FakeRoot::new(temp.path.join("root"));
        fake_root.create()?;
        fake_root.write_devices()?;
        prepared.copy_into_fake_root(&fake_root)?;
        let destination = fake_root
            .root()
            .join(metadata.device_path().trim_start_matches('/'));
        assert_eq!(
            std::fs::metadata(&destination)?.len(),
            metadata.size_bytes(),
            "metadata image length"
        );
        let work_destination = fake_root
            .root()
            .join(work_partition.device_path().trim_start_matches('/'));
        assert_eq!(
            std::fs::metadata(&work_destination)?.len(),
            0,
            "stale work image is not attached"
        );
        assert_eq!(
            std::fs::read(&stale)?,
            b"stale".to_vec(),
            "stale work image is untouched"
        );
        Ok(())
    }

    #[test]
    fn copy_into_fake_root_copies_independently() -> TestResult {
        let temp = TempDir::new("fake-root")?;
        let partition = firmware::partition(PARTITION_METADATA1);
        let length = usize::try_from(partition.size_bytes())?;
        let mut data = vec![0_u8; length];
        if let Some(first) = data.first_mut() {
            *first = 0x5a;
        }
        let images = write_images(&temp.path, &[(partition, &data)])?;
        let work = temp.path.join("work");
        let harness = EmmcHarness::new(images, &work);
        let prepared =
            harness.materialize_partitions(&[partition], MaterializeOptions::default())?;
        let fake_root = FakeRoot::new(temp.path.join("root"));
        fake_root.create()?;
        fake_root.write_devices()?;
        prepared.copy_into_fake_root(&fake_root)?;
        let destination = fake_root
            .root()
            .join(partition.device_path().trim_start_matches('/'));
        assert_eq!(
            std::fs::read(&destination)?,
            data,
            "fake root copy matches prepared image"
        );
        std::fs::write(&destination, b"changed")?;
        assert_eq!(
            std::fs::read(harness.image_path(partition))?,
            data,
            "work image is unchanged"
        );
        Ok(())
    }

    #[test]
    fn copy_rejects_mutated_prepared_image_and_retries() -> TestResult {
        let temp = TempDir::new("mutated")?;
        let partition = firmware::partition(PARTITION_METADATA1);
        let length = usize::try_from(partition.size_bytes())?;
        let mut data = vec![0_u8; length];
        if let Some(first) = data.first_mut() {
            *first = 0x11;
        }
        let images = write_images(&temp.path, &[(partition, &data)])?;
        let work = temp.path.join("work");
        let harness = EmmcHarness::new(images, &work);
        let prepared =
            harness.materialize_partitions(&[partition], MaterializeOptions::default())?;
        let fake_root = FakeRoot::new(temp.path.join("root"));
        fake_root.create()?;
        fake_root.write_devices()?;
        let destination = fake_root
            .root()
            .join(partition.device_path().trim_start_matches('/'));
        let mut mutated = data.clone();
        if let Some(first) = mutated.first_mut() {
            *first = 0x22;
        }
        std::fs::write(harness.image_path(partition), &mutated)?;
        let result = prepared.copy_into_fake_root(&fake_root);
        assert!(
            matches!(result, Err(EmuError::InvalidInput { .. })),
            "mutated image is rejected: {result:?}"
        );
        assert_eq!(
            std::fs::metadata(&destination)?.len(),
            0,
            "placeholder remains empty"
        );
        std::fs::write(harness.image_path(partition), &data)?;
        prepared.copy_into_fake_root(&fake_root)?;
        assert_eq!(
            std::fs::read(&destination)?,
            data,
            "retry publishes prepared bytes"
        );
        Ok(())
    }

    #[test]
    fn copy_rejects_missing_prepared_image_and_retries() -> TestResult {
        let temp = TempDir::new("missing")?;
        let partition = firmware::partition(PARTITION_METADATA1);
        let length = usize::try_from(partition.size_bytes())?;
        let data = vec![0x33_u8; length];
        let images = write_images(&temp.path, &[(partition, &data)])?;
        let work = temp.path.join("work");
        let harness = EmmcHarness::new(images, &work);
        let prepared =
            harness.materialize_partitions(&[partition], MaterializeOptions::default())?;
        let fake_root = FakeRoot::new(temp.path.join("root"));
        fake_root.create()?;
        fake_root.write_devices()?;
        let destination = fake_root
            .root()
            .join(partition.device_path().trim_start_matches('/'));
        std::fs::remove_file(harness.image_path(partition))?;
        let result = prepared.copy_into_fake_root(&fake_root);
        assert!(
            matches!(result, Err(EmuError::MissingInput { .. })),
            "missing image is reported: {result:?}"
        );
        assert_eq!(
            std::fs::metadata(&destination)?.len(),
            0,
            "placeholder remains empty"
        );
        std::fs::write(harness.image_path(partition), &data)?;
        prepared.copy_into_fake_root(&fake_root)?;
        assert_eq!(
            std::fs::read(&destination)?,
            data,
            "retry publishes prepared bytes"
        );
        Ok(())
    }

    #[test]
    fn copy_rejects_mismatched_pre_existing_destination() -> TestResult {
        let temp = TempDir::new("pre-existing")?;
        let partition = firmware::partition(PARTITION_METADATA1);
        let length = usize::try_from(partition.size_bytes())?;
        let data = vec![0x44_u8; length];
        let images = write_images(&temp.path, &[(partition, &data)])?;
        let work = temp.path.join("work");
        let harness = EmmcHarness::new(images, &work);
        let prepared =
            harness.materialize_partitions(&[partition], MaterializeOptions::default())?;
        let fake_root = FakeRoot::new(temp.path.join("root"));
        fake_root.create()?;
        fake_root.write_devices()?;
        let destination = fake_root
            .root()
            .join(partition.device_path().trim_start_matches('/'));
        std::fs::write(&destination, b"mismatch")?;
        let result = prepared.copy_into_fake_root(&fake_root);
        assert!(
            matches!(result, Err(EmuError::Io { .. })),
            "mismatched destination is rejected: {result:?}"
        );
        assert_eq!(
            std::fs::read(&destination)?,
            b"mismatch".to_vec(),
            "mismatched destination is preserved"
        );
        std::fs::write(&destination, &data)?;
        prepared.copy_into_fake_root(&fake_root)?;
        assert_eq!(
            std::fs::read(&destination)?,
            data,
            "matching destination is accepted"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn copy_handles_missing_and_symlink_parents() -> TestResult {
        use std::os::unix::fs::symlink;

        let temp = TempDir::new("parents")?;
        let partition = firmware::partition(PARTITION_METADATA1);
        let length = usize::try_from(partition.size_bytes())?;
        let data = vec![0x55_u8; length];
        let images = write_images(&temp.path, &[(partition, &data)])?;
        let work = temp.path.join("work");
        let harness = EmmcHarness::new(images, &work);
        let prepared =
            harness.materialize_partitions(&[partition], MaterializeOptions::default())?;
        let fake_root = FakeRoot::new(temp.path.join("root"));
        fake_root.create()?;
        std::fs::remove_dir(fake_root.root().join("dev"))?;
        prepared.copy_into_fake_root(&fake_root)?;
        let destination = fake_root
            .root()
            .join(partition.device_path().trim_start_matches('/'));
        assert_eq!(
            std::fs::read(&destination)?,
            data,
            "missing parent is created"
        );
        let symlink_root = FakeRoot::new(temp.path.join("symlink-root"));
        symlink_root.create()?;
        std::fs::remove_dir(symlink_root.root().join("dev"))?;
        let outside = temp.path.join("outside");
        std::fs::create_dir(&outside)?;
        symlink(&outside, symlink_root.root().join("dev"))?;
        let result = prepared.copy_into_fake_root(&symlink_root);
        assert!(
            matches!(result, Err(EmuError::InvalidInput { .. })),
            "symlink parent is rejected: {result:?}"
        );
        assert!(
            std::fs::read_dir(&outside)?.next().is_none(),
            "symlink parent target is untouched"
        );
        Ok(())
    }

    #[test]
    fn a_failed_publication_is_undone_and_can_be_retried() -> TestResult {
        let temp = TempDir::new("rollback")?;
        let first = firmware::partition(PARTITION_METADATA1);
        let second = firmware::partition(PARTITION_METADATA2);
        let omitted = firmware::partition(PARTITION_WORK);
        let first_data = vec![0x11_u8; usize::try_from(first.size_bytes())?];
        let second_data = vec![0x22_u8; usize::try_from(second.size_bytes())?];
        let images = write_images(&temp.path, &[(first, &first_data), (second, &second_data)])?;
        let harness = EmmcHarness::new(images, temp.path.join("work"));
        let prepared = harness
            .materialize_partitions(&[first, second, omitted], MaterializeOptions::default())?;
        let fake_root = FakeRoot::new(temp.path.join("root"));
        fake_root.create()?;
        fake_root.write_devices()?;
        let devices = fake_root.root().join("dev");
        let before = names(&devices)?;
        let [first_destination, second_destination, placeholder] =
            [first, second, omitted].map(|partition| {
                fake_root
                    .root()
                    .join(partition.device_path().trim_start_matches('/'))
            });
        std::fs::remove_file(&second_destination)?;
        let new_directory = fake_root.root().join("new");

        // The name of the second image is taken while the images are copied.
        let copies = prepared
            .images()
            .iter()
            .zip([
                (&first_destination, DestinationState::EmptyPlaceholder),
                (&second_destination, DestinationState::Absent),
            ])
            .map(|(image, (destination, state))| PlannedCopy {
                image,
                destination: destination.clone(),
                relative_parent: PathBuf::from("dev"),
                state,
            })
            .collect::<Vec<_>>();
        let written = copies
            .iter()
            .map(PlannedCopy::write)
            .collect::<Result<Vec<_>, _>>()?;
        std::fs::write(&second_destination, b"other")?;
        let mut changes = Changes::default();
        ensure_parent_dirs(fake_root.root(), Path::new("new"), &mut changes)?;
        let image = Writer::create_new(new_directory.join("image"), Access::Standard)?;
        changes.publish(image)?;
        changes.remove_placeholder(&placeholder)?;
        let error = publish_copies(&copies, written, &[], &mut changes)
            .err()
            .ok_or("the second image got the name of another file")?;
        assert_eq!(
            std::fs::read(&first_destination)?,
            first_data,
            "the first image has its name"
        );
        assert!(!placeholder.exists(), "the placeholder is gone");
        assert_eq!(names(&new_directory)?, ["image"], "the new directory");

        let error = changes.undo(error);
        assert!(
            matches!(&error, EmuError::Save(error) if error.path() == second_destination),
            "the first error is returned: {error:?}"
        );
        assert_eq!(names(&devices)?, before, "no name is new or missing");
        for path in [&first_destination, &placeholder] {
            assert_eq!(std::fs::metadata(path)?.len(), 0, "an empty placeholder");
        }
        assert_eq!(
            std::fs::read(&second_destination)?,
            b"other",
            "the other file is as it was"
        );
        assert!(!new_directory.exists(), "the directory is removed");

        std::fs::remove_file(&second_destination)?;
        prepared.copy_into_fake_root(&fake_root)?;
        assert_eq!(
            std::fs::read(&first_destination)?,
            first_data,
            "first image published on retry"
        );
        assert_eq!(
            std::fs::read(&second_destination)?,
            second_data,
            "second image published on retry"
        );
        assert!(!placeholder.exists(), "placeholder removed on retry");
        Ok(())
    }

    /// The sorted names in a directory.
    fn names(directory: &Path) -> std::io::Result<Vec<std::ffi::OsString>> {
        let mut names = std::fs::read_dir(directory)?
            .map(|entry| Ok(entry?.file_name()))
            .collect::<std::io::Result<Vec<_>>>()?;
        names.sort();
        Ok(names)
    }

    #[test]
    fn an_undoing_that_fails_is_reported() -> TestResult {
        let temp = TempDir::new("rollback-error")?;
        let placeholder = temp.path.join("placeholder");
        std::fs::create_dir(&placeholder)?;
        let kept = temp.path.join("kept");
        std::fs::write(&kept, b"new")?;
        let changes = Changes(vec![
            Change::Created(kept.clone()),
            Change::RemovedPlaceholder(placeholder.clone()),
        ]);
        let error = changes.undo(EmuError::InvalidInput {
            reason: "publication failed".to_owned(),
        });
        assert!(
            matches!(&error, EmuError::Save(error) if error.path() == placeholder),
            "the error of the undoing is returned: {error:?}"
        );
        assert!(!kept.exists(), "the other changes are undone all the same");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn an_image_whose_name_is_not_on_the_disk_is_removed() -> TestResult {
        use std::fs::{Permissions, set_permissions};
        use std::os::unix::fs::PermissionsExt as _;

        let temp = TempDir::new("no-sync")?;
        let directory = temp.path.join("work");
        std::fs::create_dir(&directory)?;
        let image = Writer::create_new(directory.join("image"), Access::Standard)?;
        // Names come and go in this directory, but nobody can open it.
        set_permissions(&directory, Permissions::from_mode(0o300))?;
        if File::open(&directory).is_ok() {
            // Except for a user who may do everything.
            return Ok(());
        }
        let mut changes = Changes::default();
        let result = changes.publish(image);
        let published = directory.join("image").exists();
        let error = result.err().map(|error| changes.undo(error));
        set_permissions(&directory, Permissions::from_mode(0o700))?;
        assert!(published, "the image had its name");
        assert!(
            matches!(&error, Some(EmuError::Save(error)) if error.took_effect()),
            "the directory could not be synced: {error:?}"
        );
        assert!(names(&directory)?.is_empty(), "the image is removed");
        Ok(())
    }

    #[test]
    fn a_prepared_image_that_vanishes_before_its_copy_is_reported() -> TestResult {
        let temp = TempDir::new("stage-missing")?;
        let partition = firmware::partition(PARTITION_METADATA1);
        let zeros = vec![0_u8; usize::try_from(partition.size_bytes())?];
        let images = write_images(&temp.path, &[(partition, &zeros)])?;
        let harness = EmmcHarness::new(images, temp.path.join("work"));
        let prepared =
            harness.materialize_partitions(&[partition], MaterializeOptions::default())?;
        let copy = PlannedCopy {
            image: prepared.images().first().ok_or("no prepared image")?,
            destination: temp.path.join("copy"),
            relative_parent: PathBuf::new(),
            state: DestinationState::Absent,
        };
        std::fs::remove_file(harness.image_path(partition))?;
        let before = names(&temp.path)?;
        let result = copy.write();
        assert!(
            matches!(result, Err(EmuError::MissingInput { .. })),
            "missing source is reported: {result:?}"
        );
        assert_eq!(names(&temp.path)?, before, "no file is left");
        Ok(())
    }

    #[test]
    fn boot_reader_exposes_direct_firmware_error() -> TestResult {
        let temp = TempDir::new("boot-error")?;
        let work = temp.path.join("work");
        std::fs::create_dir_all(&work)?;
        let harness = EmmcHarness::new(BTreeMap::new(), &work);
        let metadata_partition = firmware::partition(PARTITION_METADATA1);
        std::fs::write(
            harness.image_path(metadata_partition),
            vec![0_u8; METADATA_LEN],
        )?;
        let metadata = harness.read_boot_metadata();
        assert!(
            matches!(metadata, Err(EmuError::Firmware(_))),
            "malformed metadata is a firmware error: {metadata:?}"
        );
        let info_partition = firmware::partition(BOOT_INFO_PARTITION);
        let mut info_bytes = vec![0_u8; BOOT_INFO_LEN];
        if let Some(side) = info_bytes.get_mut(..4) {
            side.copy_from_slice(&2_u32.to_le_bytes());
        }
        std::fs::write(harness.image_path(info_partition), &info_bytes)?;
        let info = harness.read_boot_info();
        assert!(
            matches!(info, Err(EmuError::Firmware(_))),
            "malformed boot info is a firmware error: {info:?}"
        );
        std::fs::write(
            harness.image_path(metadata_partition),
            vec![0_u8; METADATA_LEN - 1],
        )?;
        let short = harness.read_boot_metadata();
        assert!(
            matches!(short, Err(EmuError::Io { .. })),
            "short metadata image is an I/O error: {short:?}"
        );
        Ok(())
    }
}
