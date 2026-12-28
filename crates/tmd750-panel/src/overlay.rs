//! The partition that keeps changed files.
//!
//! The root file system is read-only. When `ex5240-Head_main` starts, it mounts
//! [`PARTITION`] at [`MOUNT_POINT`]; a partition without an ext4 file system
//! gets a new one before. Then it mounts every [`Overlay`]. From then on a file
//! that is written below such a directory is stored on the partition and hides
//! the one of the root file system. The update from firmware 1.02 to 1.03
//! leaves the partition as it is.
//!
//! `systemd` has read its units before that, because it starts the shell whose
//! [`profile`](crate::profile) starts `ex5240-Head_main`. It finds a unit or a
//! drop-in of the partition only when it loads that unit later, as it does with
//! [`SUPPLICANT_UNIT`](crate::wlan::SUPPLICANT_UNIT).
//!
//! Firmware 1.02 and 1.03 are the same here.
//!
//! ```
//! use tmd750_panel::overlay::{Overlay, stored_path};
//!
//! // The text of /proc/mounts in a running panel.
//! let mounts = "\
//! /dev/mmcblk1p19 /mnt ext4 rw,relatime 0 0
//! overlay /etc overlay rw,lowerdir=/etc,upperdir=/mnt/upper,workdir=/mnt/work 0 0
//! ";
//! assert!(Overlay::Etc.is_mounted(mounts));
//!
//! let stored = stored_path(&"/etc/passwd".parse()?);
//! assert_eq!(stored, Some("/mnt/upper/passwd".parse()?));
//! # Ok::<(), tmd750_panel::Error>(())
//! ```

use crate::backup::AbsolutePath;
use crate::value::text_enum;

/// The device of the partition.
pub const PARTITION: &str = "/dev/mmcblk1p19";
/// Where the panel mounts the partition.
pub const MOUNT_POINT: &str = "/mnt";

text_enum! {
    /// A directory whose changed files are on the partition. The text is the
    /// path of the directory.
    pub enum Overlay: "overlay" {
        /// The configuration of the system.
        Etc = "/etc",
        /// The Bluetooth adapter and its paired devices.
        Bluetooth = "/var/lib/bluetooth",
    }
}

impl Overlay {
    /// The directory of the partition with the changed files.
    #[must_use]
    pub const fn upper(self) -> &'static str {
        match self {
            Self::Etc => "/mnt/upper",
            Self::Bluetooth => "/mnt/BT",
        }
    }

    /// The directory of the partition in which Linux prepares a change. It has
    /// to be there, and nothing else may write to it.
    #[must_use]
    pub const fn work(self) -> &'static str {
        match self {
            Self::Etc => "/mnt/work",
            Self::Bluetooth => "/mnt/BT_work",
        }
    }

    /// The command with which the panel mounts the overlay.
    ///
    /// ```
    /// use tmd750_panel::overlay::Overlay;
    ///
    /// assert_eq!(
    ///     Overlay::Etc.mount_command(),
    ///     "mount -t overlay overlay \
    ///      -o lowerdir=/etc,upperdir=/mnt/upper,workdir=/mnt/work /etc"
    /// );
    /// ```
    #[must_use]
    pub fn mount_command(self) -> String {
        let (upper, work) = (self.upper(), self.work());
        format!(
            "mount -t overlay overlay -o lowerdir={self},upperdir={upper},workdir={work} {self}"
        )
    }

    /// Whether the overlay is in place, according to the text of
    /// `/proc/mounts`. Before that, a file that is written to the directory
    /// is not stored on the partition.
    #[must_use]
    pub fn is_mounted(self, mounts: &str) -> bool {
        let upper = format!("upperdir={}", self.upper());
        let mount = |line: &str| {
            let mut fields = line.split_ascii_whitespace().skip(1);
            let is_here = fields.next() == Some(self.as_str());
            let is_overlay = fields.next() == Some("overlay");
            let mut options = fields.next().unwrap_or_default().split(',');
            is_here.then(|| is_overlay && options.any(|option| option == upper))
        };
        // A later mount hides an earlier one at the same place.
        mounts.lines().rev().find_map(mount).unwrap_or(false)
    }
}

/// Where the partition has the changed file of a path, `None` for a path that
/// is below no [`Overlay`].
///
/// A path that ends here only names the place: the file is there when it was
/// changed.
#[must_use]
pub fn stored_path(path: &AbsolutePath) -> Option<AbsolutePath> {
    Overlay::ALL.iter().find_map(|overlay| {
        let rest = path.as_str().strip_prefix(overlay.as_str())?;
        let is_below = rest.is_empty() || rest.starts_with('/');
        is_below.then(|| AbsolutePath::known(format!("{}{rest}", overlay.upper())))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// `/proc/mounts` with both overlays.
    const MOUNTS: &str = "\
/dev/root / ext4 ro,relatime 0 0
proc /proc proc rw,relatime 0 0
/dev/mmcblk1p19 /mnt ext4 rw,relatime 0 0
overlay /etc overlay rw,relatime,lowerdir=/etc,upperdir=/mnt/upper,workdir=/mnt/work 0 0
overlay /var/lib/bluetooth overlay rw,upperdir=/mnt/BT,workdir=/mnt/BT_work 0 0
";

    #[test]
    fn an_overlay_is_found_in_the_mounts() {
        assert_eq!(
            Overlay::ALL
                .iter()
                .map(|overlay| overlay.is_mounted(MOUNTS))
                .collect::<Vec<_>>(),
            [true, true],
            "both overlays"
        );
        assert!(!Overlay::Etc.is_mounted(""), "no mounts");
        for (line, what) in [
            (
                "/dev/mmcblk1p19 /etc ext4 rw,upperdir=/mnt/upper 0 0",
                "another file system",
            ),
            (
                "overlay /etc overlay rw,upperdir=/mnt/upper2 0 0",
                "another directory",
            ),
            (
                "overlay /etc2 overlay rw,upperdir=/mnt/upper 0 0",
                "another place",
            ),
            ("overlay /etc overlay", "a line without options"),
        ] {
            assert!(!Overlay::Etc.is_mounted(line), "{what}");
        }
        let hidden = format!("{MOUNTS}tmpfs /etc tmpfs rw 0 0\n");
        assert!(!Overlay::Etc.is_mounted(&hidden), "a later mount hides it");
        assert!(
            Overlay::Bluetooth.is_mounted(&hidden),
            "the other one is there"
        );
    }

    #[test]
    fn the_options_of_the_command_are_those_of_the_mount() {
        for overlay in Overlay::ALL {
            let command = overlay.mount_command();
            let words: Vec<_> = command.split(' ').collect();
            let line = match words[..] {
                ["mount", "-t", kind, source, "-o", options, directory] => {
                    format!("{source} {directory} {kind} {options} 0 0")
                }
                _ => String::new(),
            };
            assert!(overlay.is_mounted(&line), "{command}");
        }
    }

    #[test]
    fn a_changed_file_has_a_place_on_the_partition() -> TestResult {
        for (path, stored) in [
            (
                "/etc/systemd/system/a.service",
                Some("/mnt/upper/systemd/system/a.service"),
            ),
            ("/etc", Some("/mnt/upper")),
            ("/var/lib/bluetooth/settings", Some("/mnt/BT/settings")),
            ("/etc2/a", None),
            ("/usr/bin/a", None),
            ("/", None),
        ] {
            let stored = stored.map(str::parse).transpose()?;
            assert_eq!(stored_path(&path.parse()?), stored, "{path}");
        }
        for overlay in Overlay::ALL {
            for directory in [overlay.upper(), overlay.work()] {
                let is_on_partition = directory.starts_with(MOUNT_POINT);
                assert!(is_on_partition, "{directory} is on the partition");
            }
        }
        Ok(())
    }
}
