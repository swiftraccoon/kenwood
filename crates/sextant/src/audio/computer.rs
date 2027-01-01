// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! A computer with made-up sound devices, so that a test opens none of the real
//! ones. The devices never record or play anything.

use std::fmt;
use std::option;
use std::thread;
use std::time::Duration;
use std::vec;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    Data, DeviceDescription, DeviceDescriptionBuilder, DeviceId, Error, ErrorKind,
    InputCallbackInfo, OutputCallbackInfo, SampleFormat, StreamConfig, StreamInstant,
    SupportedBufferSize, SupportedStreamConfig, SupportedStreamConfigRange,
};

/// A computer that has these devices and no others. The first microphone and
/// the first speaker are the default ones.
pub(crate) fn computer(devices: &[Device]) -> cpal::Host {
    cpal::platform::CustomHost::from_host(Computer(devices.to_vec())).into()
}

/// A device with two channels at 48 kHz. Its name is that of the variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Device {
    Microphone,
    /// A microphone that cannot be opened.
    BrokenMicrophone,
    Speaker,
    /// A speaker that cannot be opened.
    BrokenSpeaker,
    /// A speaker that takes half a second to open.
    SlowSpeaker,
}

impl Device {
    const fn is_speaker(self) -> bool {
        matches!(
            self,
            Self::Speaker | Self::BrokenSpeaker | Self::SlowSpeaker
        )
    }
}

struct Computer(Vec<Device>);

impl HostTrait for Computer {
    type Devices = vec::IntoIter<Device>;
    type Device = Device;

    fn is_available() -> bool {
        true
    }

    fn devices(&self) -> Result<Self::Devices, Error> {
        Ok(self.0.clone().into_iter())
    }

    fn default_input_device(&self) -> Option<Device> {
        self.0.iter().copied().find(Device::supports_input)
    }

    fn default_output_device(&self) -> Option<Device> {
        self.0.iter().copied().find(Device::supports_output)
    }
}

impl fmt::Display for Device {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// The only format of a device.
fn format() -> SupportedStreamConfigRange {
    SupportedStreamConfigRange::new(
        2,
        48_000,
        48_000,
        SupportedBufferSize::Unknown,
        SampleFormat::F32,
    )
}

impl DeviceTrait for Device {
    type SupportedInputConfigs = option::IntoIter<SupportedStreamConfigRange>;
    type SupportedOutputConfigs = option::IntoIter<SupportedStreamConfigRange>;
    type Stream = Stream;

    fn description(&self) -> Result<DeviceDescription, Error> {
        Ok(DeviceDescriptionBuilder::new(self.to_string()).build())
    }

    fn id(&self) -> Result<DeviceId, Error> {
        Err(Error::new(ErrorKind::UnsupportedOperation))
    }

    fn supported_input_configs(&self) -> Result<Self::SupportedInputConfigs, Error> {
        Ok((!self.is_speaker()).then(format).into_iter())
    }

    fn supported_output_configs(&self) -> Result<Self::SupportedOutputConfigs, Error> {
        Ok(self.is_speaker().then(format).into_iter())
    }

    fn default_input_config(&self) -> Result<SupportedStreamConfig, Error> {
        match self {
            Self::Microphone => Ok(format().with_max_sample_rate()),
            Self::BrokenMicrophone => Err(Error::new(ErrorKind::DeviceNotAvailable)),
            Self::Speaker | Self::BrokenSpeaker | Self::SlowSpeaker => {
                Err(Error::new(ErrorKind::UnsupportedConfig))
            }
        }
    }

    fn default_output_config(&self) -> Result<SupportedStreamConfig, Error> {
        match self {
            Self::Speaker | Self::SlowSpeaker => Ok(format().with_max_sample_rate()),
            Self::BrokenSpeaker => Err(Error::new(ErrorKind::DeviceNotAvailable)),
            Self::Microphone | Self::BrokenMicrophone => {
                Err(Error::new(ErrorKind::UnsupportedConfig))
            }
        }
    }

    fn build_input_stream_raw<D, E>(
        &self,
        _: StreamConfig,
        _: SampleFormat,
        _: D,
        _: E,
        _: Option<Duration>,
    ) -> Result<Stream, Error>
    where
        D: FnMut(&Data, &InputCallbackInfo) + Send + 'static,
        E: FnMut(Error) + Send + 'static,
    {
        Ok(Stream)
    }

    fn build_output_stream_raw<D, E>(
        &self,
        _: StreamConfig,
        _: SampleFormat,
        _: D,
        _: E,
        _: Option<Duration>,
    ) -> Result<Stream, Error>
    where
        D: FnMut(&mut Data, &OutputCallbackInfo) + Send + 'static,
        E: FnMut(Error) + Send + 'static,
    {
        if matches!(self, Self::SlowSpeaker) {
            thread::sleep(Duration::from_millis(500));
        }
        Ok(Stream)
    }
}

/// An open device.
pub(crate) struct Stream;

impl StreamTrait for Stream {
    fn play(&self) -> Result<(), Error> {
        Ok(())
    }

    fn pause(&self) -> Result<(), Error> {
        Ok(())
    }

    fn buffer_size(&self) -> Result<cpal::FrameCount, Error> {
        Ok(960)
    }

    fn now(&self) -> StreamInstant {
        StreamInstant::ZERO
    }
}
