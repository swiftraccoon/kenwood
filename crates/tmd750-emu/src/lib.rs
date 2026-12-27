// The first example of the README needs the feature `unicorn`, so the README
// has doctests only with that feature.
#![cfg_attr(
    any(feature = "unicorn", not(doctest)),
    doc = include_str!("../README.md")
)]

#[cfg(test)]
use ax25_codec as _;
#[cfg(test)]
use dstar_gateway as _;
#[cfg(test)]
use dstar_gateway_server as _;
#[cfg(test)]
use dstar_station as _;
#[cfg(test)]
use flate2 as _;
#[cfg(test)]
use kiss_link as _;
#[cfg(test)]
use kiss_tnc as _;
#[cfg(test)]
use mmdvm as _;
#[cfg(test)]
use nmea_codec as _;
#[cfg(all(test, not(feature = "unicorn")))]
use tokio as _;

pub use error::{EmuError, Result};
pub use full_system::{
    DisplayMode, Drive, DriveFormat, DriveInterface, FullSystemOptions, FullSystemPlan,
    FullSystemRunResult, Machine, NetworkMode, SerialMode,
};
pub use head::{
    DEFAULT_STUBS, DeviceKind, DeviceNode, FakeRoot, HeadOptions, HeadRunPlan, HeadRunResult,
    QemuUserPlan, RunnerKind, StubBehavior, StubSpec, SysfsFile, UserModeRunner, device_nodes,
    sysfs_files,
};
pub use project::PreparedExperiment;
pub use protocol::{
    CaptureLog, FakeHeadServer, HeadState, ReplayResponder, SerialExchange, SparseMemory,
};
pub use update::{EmmcHarness, PreparedImage, PreparedOrigin, PreparedPartitions, UpdateStagePlan};

mod error;
mod full_system;
mod head;
mod link;
#[cfg(feature = "unicorn")]
pub mod mcu_emulator;
pub mod panel_update;
mod project;
pub mod protocol;
#[cfg(feature = "unicorn")]
pub mod radio;
pub mod runner;
pub mod session;
pub mod update;
mod util;
