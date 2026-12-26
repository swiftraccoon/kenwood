//! What the commands print and write.

use std::error::Error;
use std::fmt::Display;
use std::path::Path;

use cli_console::variables::{EnvFile, Names};
use cli_console::{Exit, aprintln};
use durable_file::{Access, Writer};
use tmd750_fw::artifact::{Artifact, ArtifactKind, ArtifactOrigin, FirmwareSet};
use tmd750_fw::dtb::parse_dtb_info;
use tmd750_fw::firmware::{
    BOOT_INFO_LEN, BootInfo, BootMetadata, FirmwareError, HeaderRecord, METADATA_LEN, PARTITIONS,
};
use tmd750_fw::image::read_range;
use tmd750_fw::mcu::LOAD_ADDRESS;
use tmd750_fw::release::{FileKind, FirmwareFile, FirmwareVersion, Part};
use tmd750_fw::rootfs::{Content, Difference, Inventory};

use crate::Manifest;

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

/// Variable with the mask of an archive's prefix.
const PREFIX_MASK: &str = "TMD750_V103_PREFIX_MASK";
/// Variable with the key of the release in an archive.
const KEY: &str = "TMD750_V103_KEY";
const NAMES: Names = Names {
    paths: &[],
    secrets: &[PREFIX_MASK, KEY],
};

/// Open a firmware file. Only an update archive needs the variables.
fn open(path: &Path, env: &EnvFile) -> Result<FirmwareFile> {
    let mut file = FirmwareFile::open(path)?;
    if file.is_locked() {
        let variables = env.load(NAMES)?;
        file.unlock(variables.secret(PREFIX_MASK)?, variables.secret(KEY)?)
            .map_err(name_variable)?;
    }
    Ok(file)
}

/// Begin the error about a wrong mask or key with the name of its variable.
fn name_variable(error: tmd750_fw::Error) -> Box<dyn Error + Send + Sync> {
    match error {
        tmd750_fw::Error::Firmware(error @ FirmwareError::PrefixMaskMismatch) => {
            format!("{PREFIX_MASK}: {error}").into()
        }
        tmd750_fw::Error::Firmware(error @ FirmwareError::KeyMismatch) => {
            format!("{KEY}: {error}").into()
        }
        error => error.into(),
    }
}

/// A value, or `none` where a file has none.
fn or_none<T: Display>(value: Option<T>) -> String {
    value.map_or_else(|| "none".to_owned(), |value| value.to_string())
}

/// Begin the error about the content of a file with its path.
fn in_file<E: Display>(path: &Path) -> impl FnOnce(E) -> String {
    move |error| format!("{}: {error}", path.display())
}

/// What a file is, such as `release of firmware 1.02`.
fn describe(file: &FirmwareFile) -> String {
    let kind = file.kind();
    match file.version() {
        Some(FirmwareVersion::V102) => format!("{kind} of firmware 1.02"),
        Some(FirmwareVersion::V103) => format!("{kind} of firmware 1.03"),
        None => kind.to_string(),
    }
}

fn print_records(header: &str, records: &[HeaderRecord; 3]) {
    for (index, record) in records.iter().enumerate() {
        let (version, size) = (&record.version, record.size);
        aprintln!("{header} record {index}: {version} ({size} bytes)");
    }
}

pub(crate) fn inspect(path: &Path, env: &EnvFile) -> Result<()> {
    let mut file = FirmwareFile::open(path)?;
    let mut prefix = None;
    let mut missing = None;
    if file.is_locked() {
        let variables = env.load(NAMES)?;
        missing = NAMES
            .secrets
            .iter()
            .find(|variable| !variables.is_set(variable));
        if variables.is_set(PREFIX_MASK) {
            let mask = variables.secret(PREFIX_MASK)?;
            prefix = Some(file.prefix(mask).map_err(name_variable)?);
            if variables.is_set(KEY) {
                file.unlock(mask, variables.secret(KEY)?)
                    .map_err(name_variable)?;
            }
        }
    }

    aprintln!("{}", describe(&file));
    if let Some(records) = &prefix {
        print_records("prefix", records);
    }
    for part in Part::ALL {
        if let Some(range) = file.range(part) {
            let (name, length) = (part.name(), range.end - range.start);
            aprintln!("{name} offset {:#x}, length {length:#x}", range.start);
        }
    }
    if let Some(header) = file.panel() {
        print_records("panel", &header.records);
    }
    for (side, uuid) in file.uuids().into_iter().flatten().enumerate() {
        aprintln!("uuid side {side}: {uuid}");
    }
    if let Some(deck) = file.deck() {
        aprintln!("deck marker: {}", or_none(deck.marker()));
        let expected = deck.vector_table().is_deck_table();
        aprintln!("deck vector table as expected: {expected}");
        for section in deck.sections() {
            aprintln!(
                "deck section {}: offset {:#x}, length {:#x}, version {}",
                section.index(),
                section.offset(),
                section.length(),
                section.version()
            );
        }
    }
    if let Some(variable) = missing {
        aprintln!("note: the archive is encrypted; set {variable} to see more");
    }
    Ok(())
}

pub(crate) fn extract(path: &Path, env: &EnvFile, part: Part, output: &Path) -> Result<()> {
    let mut new = Writer::create_new(output, Access::Standard)?;
    let length = open(path, env)?.write_part(part, &mut new)?;
    new.finish()?;
    aprintln!("wrote {length} bytes to {}", output.display());
    Ok(())
}

#[cfg(unix)]
pub(crate) fn files(path: &Path, env: &EnvFile, debugfs: &Path, output: &Path) -> Result<()> {
    let inventory = Inventory::extract(&open(path, env)?, debugfs, output)?;
    let paths = inventory.entries().len();
    aprintln!(
        "extracted sysroot to {} from {paths} paths",
        output.display()
    );
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn files(_: &Path, _: &EnvFile, _: &Path, _: &Path) -> Result<()> {
    Err("the command files requires Unix".into())
}

pub(crate) fn device_tree(path: &Path, env: &EnvFile) -> Result<()> {
    let tree = open(path, env)?.read_part(Part::DeviceTree)?;
    let info = parse_dtb_info(&tree).map_err(in_file(path))?;
    aprintln!("model: {}", or_none(info.model()));
    let names = info.compatible();
    let names = (!names.is_empty()).then(|| names.join(" "));
    aprintln!("compatible: {}", or_none(names));
    aprintln!("bootargs: {}", or_none(info.bootargs()));
    aprintln!("stdout-path: {}", or_none(info.stdout_path()));
    let [base, size] = [info.memory_base(), info.memory_size()]
        .map(|value| or_none(value.map(|value| format!("{value:#x}"))));
    aprintln!("memory: base {base}, size {size}");
    let (address, size) = (info.address_cells(), info.size_cells());
    aprintln!("cells: address {address}, size {size}");
    Ok(())
}

pub(crate) fn deck(path: &Path, env: &EnvFile) -> Result<()> {
    let file = open(path, env)?;
    let deck = file.deck().ok_or_else(|| tmd750_fw::Error::MissingPart {
        path: path.to_owned(),
        kind: file.kind(),
        part: Part::Deck,
    })?;
    match deck.entry_point() {
        Some(address) => aprintln!("entry point: {address:#x}"),
        None => aprintln!("entry point: none in the reset vector"),
    }
    for section in deck.sections() {
        let address = match section.index() {
            0 => LOAD_ADDRESS.to_string(),
            _ => "none".to_owned(),
        };
        aprintln!(
            "region section-{}: file offset {:#x}, length {:#x}, load address {address}",
            section.index(),
            section.offset(),
            section.length()
        );
    }
    Ok(())
}

fn summary(label: &str, inventory: &Inventory) {
    let files = inventory
        .entries()
        .values()
        .filter(|entry| matches!(entry.content(), Content::Regular(_)))
        .count();
    let (paths, geometry) = (inventory.entries().len(), inventory.geometry());
    aprintln!(
        "{label} paths={paths} files={files} image_bytes={} filesystem_bytes={} block_bytes={} \
         recorded_errors={} needs_recovery={} error_state={}",
        geometry.image_bytes(),
        geometry.filesystem_bytes(),
        geometry.block_bytes(),
        geometry.recorded_errors(),
        geometry.needs_recovery(),
        geometry.error_state()
    );
}

pub(crate) fn inventory(path: &Path, env: &EnvFile, debugfs: &Path) -> Result<()> {
    let inventory = Inventory::read(&open(path, env)?, debugfs)?;
    summary("input", &inventory);
    for (name, entry) in inventory.entries() {
        aprintln!(
            "{:06o} {} {} {name:?} {}",
            entry.mode(),
            entry.uid(),
            entry.gid(),
            entry.content()
        );
    }
    Ok(())
}

pub(crate) fn compare_rootfs(
    baseline: &Path,
    candidate: &Path,
    env: &EnvFile,
    debugfs: &Path,
) -> Result<Exit> {
    let baseline = Inventory::read(&open(baseline, env)?, debugfs)?;
    let candidate = Inventory::read(&open(candidate, env)?, debugfs)?;
    summary("baseline", &baseline);
    summary("candidate", &candidate);
    let difference = baseline.compare(&candidate);
    for (kind, paths) in [
        ("missing", &difference.missing),
        ("added", &difference.added),
        ("content", &difference.content),
        ("metadata", &difference.metadata),
    ] {
        aprintln!("{kind}={}", paths.len());
        for path in paths {
            aprintln!("{kind} {path:?}");
        }
    }
    if difference == Difference::default() {
        Ok(Exit::Success)
    } else {
        Ok(Exit::Different)
    }
}

/// What a manifest says about a release or an update archive.
fn release_kind(path: &Path) -> Result<(FirmwareVersion, ArtifactKind)> {
    let file = FirmwareFile::open(path)?;
    match (file.kind(), file.version()) {
        (FileKind::Release, Some(FirmwareVersion::V102)) => {
            Ok((FirmwareVersion::V102, ArtifactKind::V102Release))
        }
        (FileKind::Archive, _) => Ok((FirmwareVersion::V103, ArtifactKind::V103Archive)),
        _ => Err(format!(
            "{}: expected a 1.02 release or an update archive, but it is a {}",
            path.display(),
            describe(&file)
        )
        .into()),
    }
}

pub(crate) fn manifest(args: Manifest) -> Result<()> {
    let mut version = args.version.map(FirmwareVersion::from);
    let mut inputs = Vec::new();
    if let Some(path) = args.file {
        let (found, kind) = release_kind(&args.root.join(&path))?;
        version = Some(found);
        inputs.push((kind, path, ArtifactOrigin::Factory));
    }
    for (number, path) in args.partition {
        let kind = ArtifactKind::Partition(number);
        inputs.push((kind, path, ArtifactOrigin::Capture));
    }
    let version = version
        .filter(|_| !inputs.is_empty())
        .ok_or("supply at least one release or partition")?;
    let mut set = FirmwareSet::new(version);
    for (kind, path, origin) in inputs {
        let artifact = Artifact::from_file(&args.root, kind, path, origin)?;
        aprintln!("{kind} {}", artifact.digest());
        set.insert(artifact)?;
    }
    set.store(&args.output)?;
    Ok(())
}

pub(crate) fn verify(manifest: &Path, root: &Path) -> Result<()> {
    let verified = FirmwareSet::load(manifest)?.verify(root)?;
    for item in &verified {
        aprintln!("{} {} {}", item.kind(), item.path(), item.digest());
    }
    let (version, count) = (verified.version(), verified.count());
    aprintln!("{version} manifest verified: {count} artifacts");
    Ok(())
}

pub(crate) fn layout() {
    for partition in PARTITIONS {
        aprintln!(
            "p{} {} start={} sectors={} bytes={} measured={}",
            partition.device_number(),
            partition.name(),
            partition.start_sector(),
            partition.sectors(),
            partition.size_bytes(),
            or_none(partition.measured_size_bytes())
        );
    }
}

pub(crate) fn metadata(image: &Path) -> Result<()> {
    let start = read_range(image, 0, METADATA_LEN)?;
    let metadata = BootMetadata::parse(&start).map_err(in_file(image))?;
    aprintln!(
        "version={} size={} descriptor={} crc={:08x}",
        metadata.version(),
        metadata.metadata_size(),
        metadata.descriptor_offset(),
        metadata.crc32()
    );
    aprintln!(
        "active={} previous={} banks={} states={:02x?} images={}",
        metadata.active_index(),
        metadata.previous_active_index(),
        metadata.bank_count(),
        metadata.bank_states(),
        metadata.num_images()
    );
    Ok(())
}

pub(crate) fn boot_info(image: &Path) -> Result<()> {
    let start = read_range(image, 0, BOOT_INFO_LEN)?;
    let boot = BootInfo::parse(&start).map_err(in_file(image))?;
    aprintln!("boot_side={}", boot.boot_side());
    for (side, versions) in boot.versions().iter().enumerate() {
        aprintln!("side {side} {versions:?}");
    }
    Ok(())
}
