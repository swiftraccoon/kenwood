//! The partitions of a manifest, copied for one experiment.

use std::collections::BTreeMap;
use std::fs;

use tmd750_fw::artifact::{ArtifactDigest, ArtifactKind, VerifiedSet};
use tmd750_fw::firmware::{PartitionNumber, partition_by_device_number};
use tmd750_fw::release::FirmwareVersion;

use crate::session::{FirmwareMode, Identity, RadioProfile};
use crate::update::{AbsentWorkPolicy, MaterializeOptions, ReserveLengthPolicy};
use crate::{EmmcHarness, EmuError, PreparedPartitions, Result};

/// Copies of the partitions that an experiment needs, and a profile that names
/// them and the firmware.
///
/// The copies are in a temporary directory that is gone when this value is
/// dropped. What was copied on into a [`FakeRoot`](crate::FakeRoot) stays.
///
/// ```no_run
/// use std::path::Path;
/// use tmd750_emu::session::VirtualRadio;
/// use tmd750_emu::update::ReserveLengthPolicy;
/// use tmd750_emu::{FakeRoot, PreparedExperiment};
/// use tmd750_fw::artifact::FirmwareSet;
/// use tmd750_fw::firmware::PartitionNumber;
///
/// // The files that the manifest names are below `images`.
/// let files = FirmwareSet::load(Path::new("files.json"))?.verify(Path::new("images"))?;
/// let experiment = PreparedExperiment::prepare(
///     &files, &[PartitionNumber::new(6)?], ReserveLengthPolicy::Nominal,
/// )?;
/// let root = FakeRoot::new("work/root");
/// root.create()?;
/// root.write_devices()?;
/// experiment.media().copy_into_fake_root(&root)?;
/// let session = VirtualRadio::modeled(experiment.profile().clone())?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct PreparedExperiment {
    _storage: tempfile::TempDir,
    media: PreparedPartitions,
    profile: RadioProfile,
}

impl PreparedExperiment {
    /// Copy the partitions of `selection`.
    ///
    /// The manifest must have the release of its firmware version and each of these
    /// partitions, `work` too. The copies are compared with it again. The release
    /// only names the firmware of the profile; its content is not read as firmware.
    ///
    /// The profile tells the storage by a digest of the numbers and the origins of
    /// the partitions and of the lengths and digests of the files, compressed and
    /// not. So a file can be moved, but compressing it makes another profile.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidPlan`] when `selection` is empty or names a
    /// partition twice and when the manifest lacks a file, [`EmuError::Image`] when
    /// a copy does not have the content that the manifest says, the errors of
    /// [`EmmcHarness::materialize_partitions`], and [`EmuError::Io`] or
    /// [`EmuError::Stream`] when the temporary directory cannot be used.
    pub fn prepare(
        files: &VerifiedSet,
        selection: &[PartitionNumber],
        reserve_length: ReserveLengthPolicy,
    ) -> Result<Self> {
        if selection.is_empty() || selection.len() > tmd750_fw::firmware::PARTITIONS.len() {
            return Err(invalid_selection());
        }
        let mut numbers = selection.to_vec();
        numbers.sort_unstable();
        let count = numbers.len();
        numbers.dedup();
        if numbers.len() != count {
            return Err(invalid_selection());
        }
        let required = |kind| {
            files.get(kind).ok_or_else(|| EmuError::InvalidPlan {
                reason: format!("the manifest has no {kind}"),
            })
        };
        let (mode, kind) = match files.version() {
            FirmwareVersion::V102 => (FirmwareMode::V102, ArtifactKind::V102Release),
            FirmwareVersion::V103 => (FirmwareMode::V103, ArtifactKind::V103Archive),
        };
        let release = required(kind)?;
        let storage = tempfile::tempdir()?;
        let mut captures = BTreeMap::new();
        let mut partitions = Vec::with_capacity(count);
        let mut inputs = Vec::with_capacity(count);
        for number in numbers {
            let artifact = required(ArtifactKind::Partition(number))?;
            let target = storage.path().join(format!("capture-{number}"));
            let _bytes = fs::copy(artifact.resolved_path(), &target)
                .map_err(|error| EmuError::io(&target, error))?;
            artifact
                .digest()
                .verify_file(&target)
                .map_err(tmd750_fw::Error::from)?;
            partitions.push(partition_by_device_number(number));
            inputs.push((number, artifact.digest(), artifact.origin()));
            let _none = captures.insert(number, target);
        }
        let harness = EmmcHarness::new(captures, storage.path().join("images"));
        let media = harness.materialize_partitions(
            &partitions,
            MaterializeOptions {
                absent_work: AbsentWorkPolicy::Fail,
                reserve_length,
            },
        )?;
        let expanded: Vec<_> = media
            .images()
            .iter()
            .map(crate::PreparedImage::digest)
            .collect();
        let description = serde_json::to_vec(&("emmc-v1", inputs, expanded))?;
        let profile = RadioProfile::new(
            Identity::new(mode.as_str(), release.digest().sha256)?,
            Identity::new("emmc-v1", ArtifactDigest::of_bytes(&description).sha256)?,
            mode,
        )?;
        Ok(Self {
            _storage: storage,
            media,
            profile,
        })
    }

    /// The copies, in the order of the partition numbers.
    #[must_use]
    pub const fn media(&self) -> &PreparedPartitions {
        &self.media
    }

    /// The profile for the sessions of this experiment.
    #[must_use]
    pub const fn profile(&self) -> &RadioProfile {
        &self.profile
    }
}

fn invalid_selection() -> EmuError {
    EmuError::InvalidPlan {
        reason: "select at least one partition and supply each device number once".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::path::Path;

    use flate2::Compression;
    use flate2::write::GzEncoder;
    use tmd750_fw::artifact::{Artifact, ArtifactError, ArtifactOrigin, FirmwareSet};

    use super::*;
    use crate::session::{ScriptStep, VirtualRadio, compare_scripted};
    use crate::{CaptureLog, SerialExchange};

    type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

    fn fixture(root: &Path) -> TestResult<VerifiedSet> {
        let mut set = FirmwareSet::new(FirmwareVersion::V102);
        fs::write(root.join("release"), b"synthetic release")?;
        set.insert(Artifact::from_file(
            root,
            ArtifactKind::V102Release,
            "release",
            ArtifactOrigin::Synthetic,
        )?)?;
        for number in [1, 2] {
            let partition = partition_by_device_number(PartitionNumber::new(number)?);
            let name = format!("capture-{number}.gz");
            let file = fs::File::create(root.join(&name))?;
            let mut encoder = GzEncoder::new(file, Compression::fast());
            encoder.write_all(&vec![number; usize::try_from(partition.size_bytes())?])?;
            let _file = encoder.finish()?;
            set.insert(Artifact::from_file(
                root,
                ArtifactKind::Partition(partition.device_number()),
                name,
                ArtifactOrigin::Synthetic,
            )?)?;
        }
        Ok(set.verify(root)?)
    }

    #[test]
    fn profile_tracks_only_the_selected_captures() -> TestResult {
        let root = tempfile::tempdir()?;
        let files = fixture(root.path())?;
        let p1 = PartitionNumber::new(1)?;
        let p2 = PartitionNumber::new(2)?;
        let prepare = |numbers: &[PartitionNumber]| {
            PreparedExperiment::prepare(&files, numbers, ReserveLengthPolicy::Nominal)
        };
        assert!(
            matches!(prepare(&[]), Err(EmuError::InvalidPlan { .. })),
            "empty selection"
        );
        assert!(
            matches!(prepare(&[p1, p1]), Err(EmuError::InvalidPlan { .. })),
            "duplicate number"
        );
        let both = prepare(&[p1, p2])?;
        assert_eq!(
            both.profile(),
            prepare(&[p2, p1])?.profile(),
            "canonical order"
        );
        let single = prepare(&[p1])?;
        assert_eq!(single.media().images().len(), 1, "no unselected partition");
        assert_ne!(
            single.profile().media(),
            both.profile().media(),
            "different selection"
        );
        assert_ne!(
            single.profile().media(),
            prepare(&[p2])?.profile().media(),
            "another partition"
        );
        fs::write(root.path().join("capture-2.gz"), b"changed")?;
        let changed = prepare(&[p1, p2]);
        assert!(
            matches!(
                changed,
                Err(EmuError::Image(tmd750_fw::Error::Artifact(
                    ArtifactError::Mismatch { .. }
                )))
            ),
            "a file that changed since: {changed:?}"
        );
        Ok(())
    }

    #[test]
    fn a_profile_does_not_tell_the_name_of_a_file_but_its_compression() -> TestResult {
        let root = tempfile::tempdir()?;
        let _files = fixture(root.path())?;
        let p1 = PartitionNumber::new(1)?;
        let raw = vec![1; usize::try_from(partition_by_device_number(p1).size_bytes())?];
        fs::write(root.path().join("raw"), &raw)?;
        fs::write(root.path().join("moved"), &raw)?;
        let profile = |name: &str| -> TestResult<RadioProfile> {
            let mut set = FirmwareSet::new(FirmwareVersion::V102);
            for (kind, name) in [
                (ArtifactKind::V102Release, "release"),
                (ArtifactKind::Partition(p1), name),
            ] {
                let origin = ArtifactOrigin::Synthetic;
                set.insert(Artifact::from_file(root.path(), kind, name, origin)?)?;
            }
            let files = set.verify(root.path())?;
            let reserve = ReserveLengthPolicy::Nominal;
            Ok(PreparedExperiment::prepare(&files, &[p1], reserve)?
                .profile()
                .clone())
        };
        assert_eq!(profile("raw")?, profile("moved")?, "another name");
        assert_ne!(profile("raw")?, profile("capture-1.gz")?, "compressed");
        Ok(())
    }

    #[test]
    fn a_manifest_needs_the_release_and_the_selected_partitions() -> TestResult {
        let root = tempfile::tempdir()?;
        let files = fixture(root.path())?;
        let missing = |files: &VerifiedSet, number| -> TestResult<String> {
            let selection = [PartitionNumber::new(number)?];
            let reserve = ReserveLengthPolicy::Nominal;
            match PreparedExperiment::prepare(files, &selection, reserve) {
                Err(EmuError::InvalidPlan { reason }) => Ok(reason),
                other => Err(format!("partition {number}: {other:?}").into()),
            }
        };
        assert_eq!(
            missing(&files, 3)?,
            "the manifest has no partition 3",
            "no capture"
        );
        let mut set = FirmwareSet::new(FirmwareVersion::V103);
        set.insert(Artifact::from_file(
            root.path(),
            ArtifactKind::Partition(PartitionNumber::new(1)?),
            "capture-1.gz",
            ArtifactOrigin::Synthetic,
        )?)?;
        assert_eq!(
            missing(&set.verify(root.path())?, 1)?,
            "the manifest has no 1.03 archive",
            "no release"
        );
        Ok(())
    }

    #[test]
    fn fork_rewind_and_identify_one_changed_reply() -> TestResult {
        let root = tempfile::tempdir()?;
        let inputs = PreparedExperiment::prepare(
            &fixture(root.path())?,
            &[PartitionNumber::new(1)?],
            ReserveLengthPolicy::Nominal,
        )?;
        let radio = |response: &[u8]| {
            let mut log = CaptureLog::new();
            log.push(SerialExchange::new(None, b"request", response)?)?;
            VirtualRadio::recorded(inputs.profile().clone(), &log)
        };
        let mut stock = radio(b"original")?;
        let initial = stock.checkpoint();
        let mut same = stock.fork();
        let script = [ScriptStep::Tick, ScriptStep::SendBytes(b"request".to_vec())];
        let control = compare_scripted(&mut stock, &mut same, &script);
        assert!(control.matches(), "unchanged branch: {control:?}");
        stock.restore(&initial)?;
        let mut changed = radio(b"changed")?;
        let result = compare_scripted(&mut stock, &mut changed, &script);
        assert_eq!(
            result
                .first_divergence()
                .ok_or("missing reply difference")?
                .step(),
            1,
            "only the second step changes: {result:?}"
        );
        Ok(())
    }
}
