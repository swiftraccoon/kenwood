// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! Makes an application for macOS out of the program (`--bundle`).
//!
//! macOS lets a program use the microphone only if its `Info.plist` says why;
//! see [Apple's documentation][apple].
//!
//! [apple]: https://developer.apple.com/documentation/bundleresources/requesting-authorization-for-media-capture-on-macos

use std::error::Error;
use std::fmt;
use std::fs::File;
use std::io;
use std::path::Path;

use durable_file::{Access, Writer};

/// The application that `--bundle` creates without a path.
pub(crate) const DESTINATION: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/Sextant.app");

/// Why there is no complete application.
#[derive(Debug)]
pub(crate) enum BundleError {
    /// This is not macOS.
    Platform,
    /// The program was not copied.
    Executable(io::Error),
    /// A file or a directory was not saved.
    Save(durable_file::Error),
}

impl fmt::Display for BundleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Platform => f.write_str("--bundle requires macOS"),
            Self::Executable(error) => {
                write!(
                    f,
                    "the executable could not be copied into the bundle: {error}"
                )
            }
            Self::Save(error) => error.fmt(f),
        }
    }
}

impl Error for BundleError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Executable(error) => Some(error),
            Self::Save(error) => Some(error),
            Self::Platform => None,
        }
    }
}

/// Creates an application with a copy of the running program.
pub(crate) fn create(destination: &Path) -> Result<(), BundleError> {
    if !cfg!(target_os = "macos") {
        return Err(BundleError::Platform);
    }
    let binary = std::env::current_exe().map_err(BundleError::Executable)?;
    create_bundle(&binary, destination)
}

/// Creates an application, or replaces the program and the `Info.plist` of one.
/// Its other files stay. A file that cannot be replaced stays as it was.
fn create_bundle(binary: &Path, destination: &Path) -> Result<(), BundleError> {
    let mut source = File::open(binary).map_err(BundleError::Executable)?;
    let contents = destination.join("Contents");
    let directory = contents.join("MacOS");
    durable_file::create_directories(&directory, Access::Standard).map_err(BundleError::Save)?;
    let executable =
        Writer::replace(directory.join("sextant"), Access::Standard).map_err(BundleError::Save)?;
    let _length = source
        .metadata()
        .and_then(|metadata| executable.file().set_permissions(metadata.permissions()))
        .and_then(|()| io::copy(&mut source, &mut executable.file()))
        .map_err(BundleError::Executable)?;
    executable.finish().map_err(BundleError::Save)?;
    let metadata = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
    <key>CFBundleExecutable</key><string>sextant</string>
    <key>CFBundleIdentifier</key><string>dev.swiftraccoon.sextant</string>
    <key>CFBundleName</key><string>Sextant</string>
    <key>CFBundleDisplayName</key><string>Sextant</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleVersion</key><string>{version}</string>
    <key>CFBundleShortVersionString</key><string>{version}</string>
    <key>NSMicrophoneUsageDescription</key>
    <string>Sextant captures microphone audio for D-STAR voice transmission.</string>
    <key>NSHighResolutionCapable</key><true/>
</dict></plist>
"#,
        version = env!("CARGO_PKG_VERSION")
    );
    durable_file::replace(contents.join("Info.plist"), metadata, Access::Standard)
        .map_err(BundleError::Save)
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn Error>>;

    #[test]
    fn a_bundle_gets_the_current_executable() -> TestResult {
        let directory = tempfile::tempdir()?;
        let binary = directory.path().join("binary");
        let bundle = directory.path().join("Sextant.app");
        let resource = bundle.join("Contents/icon");
        let executable = bundle.join("Contents/MacOS/sextant");
        for build in ["first", "second"] {
            std::fs::write(&binary, build)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;

                std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755))?;
            }
            create_bundle(&binary, &bundle)?;
            assert_eq!(std::fs::read_to_string(&executable)?, build, "the program");
            assert_eq!(
                std::fs::metadata(&executable)?.permissions(),
                std::fs::metadata(&binary)?.permissions(),
                "it can be started"
            );
            let metadata = std::fs::read_to_string(bundle.join("Contents/Info.plist"))?;
            assert!(
                metadata.contains("NSMicrophoneUsageDescription"),
                "purpose of the microphone: {metadata}"
            );
            std::fs::write(&resource, "icon")?;
        }
        assert!(resource.exists(), "other files stay");
        Ok(())
    }
}
