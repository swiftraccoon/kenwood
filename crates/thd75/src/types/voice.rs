//! The four voice messages of the radio.
//!
//! | Menu | Setting |
//! |------|---------|
//! | 310 | list of the messages, to record, play and clear them |
//! | 311 | whether the speaker plays a message while the radio sends it; default on |
//! | 312 | message that answers a D-STAR call by itself: off (default) or 1 to 4 |
//!
//! Message 1 holds 30 seconds, the others 15 seconds each.

use crate::error::ValidationError;

/// One of the four voice messages.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VoiceMessage {
    channel: VoiceChannel,
    name: VoiceMessageName,
    duration_secs: u8,
    repeat: bool,
    repeat_interval: RepeatInterval,
}

impl VoiceMessage {
    /// Checks the length of a message.
    ///
    /// # Errors
    ///
    /// [`ValidationError::VoiceMessageDurationOutOfRange`] above 30 seconds for
    /// message 1 and above 15 seconds for the others.
    pub fn new(
        channel: VoiceChannel,
        name: VoiceMessageName,
        duration_secs: u8,
        repeat: bool,
        repeat_interval: RepeatInterval,
    ) -> Result<Self, ValidationError> {
        let maximum = channel.max_duration_secs();
        if duration_secs > maximum {
            return Err(ValidationError::VoiceMessageDurationOutOfRange {
                channel: channel.number(),
                seconds: duration_secs,
                maximum,
            });
        }
        Ok(Self {
            channel,
            name,
            duration_secs,
            repeat,
            repeat_interval,
        })
    }

    /// Number of the message.
    #[must_use]
    pub const fn channel(&self) -> VoiceChannel {
        self.channel
    }

    /// Its name.
    #[must_use]
    pub const fn name(&self) -> &VoiceMessageName {
        &self.name
    }

    /// Its length in seconds, 0 if nothing is recorded.
    #[must_use]
    pub const fn duration_secs(&self) -> u8 {
        self.duration_secs
    }

    /// Whether the radio repeats it.
    #[must_use]
    pub const fn repeat(&self) -> bool {
        self.repeat
    }

    /// The pause before a repetition.
    #[must_use]
    pub const fn repeat_interval(&self) -> RepeatInterval {
        self.repeat_interval
    }
}

/// Number of a voice message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VoiceChannel {
    /// Message 1, up to 30 seconds.
    Ch1,
    /// Message 2, up to 15 seconds.
    Ch2,
    /// Message 3, up to 15 seconds.
    Ch3,
    /// Message 4, up to 15 seconds.
    Ch4,
}

impl VoiceChannel {
    /// The number, 1 to 4.
    #[must_use]
    pub const fn number(self) -> u8 {
        match self {
            Self::Ch1 => 1,
            Self::Ch2 => 2,
            Self::Ch3 => 3,
            Self::Ch4 => 4,
        }
    }

    /// Longest recording in seconds.
    #[must_use]
    pub const fn max_duration_secs(self) -> u8 {
        match self {
            Self::Ch1 => 30,
            Self::Ch2 | Self::Ch3 | Self::Ch4 => 15,
        }
    }
}

/// Name of a voice message, up to 8 bytes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct VoiceMessageName(String);

impl VoiceMessageName {
    /// Most bytes of a name.
    pub const MAX_LEN: usize = 8;

    /// Checks the length of a name.
    ///
    /// # Errors
    ///
    /// [`ValidationError::VoiceMessageNameTooLong`] above 8 bytes.
    pub fn new(text: &str) -> Result<Self, ValidationError> {
        if text.len() <= Self::MAX_LEN {
            Ok(Self(text.to_owned()))
        } else {
            Err(ValidationError::VoiceMessageNameTooLong { len: text.len() })
        }
    }

    /// The text of the name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Pause before a voice message is repeated, 0 to 60 seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct RepeatInterval(u8);

impl RepeatInterval {
    /// Longest pause in seconds.
    pub const MAX: u8 = 60;

    /// Checks a pause in seconds.
    ///
    /// # Errors
    ///
    /// [`ValidationError::VoiceRepeatIntervalOutOfRange`] above 60.
    pub const fn new(seconds: u8) -> Result<Self, ValidationError> {
        if seconds <= Self::MAX {
            Ok(Self(seconds))
        } else {
            Err(ValidationError::VoiceRepeatIntervalOutOfRange { seconds })
        }
    }

    /// The pause in seconds.
    #[must_use]
    pub const fn as_seconds(self) -> u8 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_channel_numbers() {
        assert_eq!(VoiceChannel::Ch1.number(), 1);
        assert_eq!(VoiceChannel::Ch2.number(), 2);
        assert_eq!(VoiceChannel::Ch3.number(), 3);
        assert_eq!(VoiceChannel::Ch4.number(), 4);
    }

    #[test]
    fn voice_channel_max_durations() {
        assert_eq!(VoiceChannel::Ch1.max_duration_secs(), 30);
        assert_eq!(VoiceChannel::Ch2.max_duration_secs(), 15);
        assert_eq!(VoiceChannel::Ch3.max_duration_secs(), 15);
        assert_eq!(VoiceChannel::Ch4.max_duration_secs(), 15);
    }

    #[test]
    fn voice_message_duration_tracks_channel_capacity() -> Result<(), ValidationError> {
        let name = VoiceMessageName::new("CQ")?;
        let repeat_interval = RepeatInterval::new(10)?;
        let ch1 = VoiceMessage::new(VoiceChannel::Ch1, name.clone(), 30, true, repeat_interval)?;
        assert_eq!(ch1.duration_secs(), 30);
        assert!(ch1.repeat());
        assert_eq!(ch1.name(), &name);
        assert_eq!(ch1.repeat_interval(), repeat_interval);

        assert!(matches!(
            VoiceMessage::new(VoiceChannel::Ch2, name, 16, false, repeat_interval),
            Err(ValidationError::VoiceMessageDurationOutOfRange {
                channel: 2,
                seconds: 16,
                maximum: 15,
            })
        ));
        Ok(())
    }

    #[test]
    fn voice_message_name_valid() -> Result<(), Box<dyn std::error::Error>> {
        let name = VoiceMessageName::new("CQ Call")?;
        assert_eq!(name.as_str(), "CQ Call");
        Ok(())
    }

    #[test]
    fn voice_message_name_max_length() -> Result<(), Box<dyn std::error::Error>> {
        let name = VoiceMessageName::new("12345678")?;
        assert_eq!(name.as_str().len(), 8);
        Ok(())
    }

    #[test]
    fn voice_message_name_too_long() {
        assert!(matches!(
            VoiceMessageName::new("123456789"),
            Err(ValidationError::VoiceMessageNameTooLong { len: 9 })
        ));
    }

    #[test]
    fn repeat_interval_valid_range() {
        assert!(RepeatInterval::new(0).is_ok());
        assert!(RepeatInterval::new(30).is_ok());
        assert!(RepeatInterval::new(60).is_ok());
    }

    #[test]
    fn repeat_interval_invalid() {
        assert!(matches!(
            RepeatInterval::new(61),
            Err(ValidationError::VoiceRepeatIntervalOutOfRange { seconds: 61 })
        ));
    }

    #[test]
    fn repeat_interval_value() -> Result<(), Box<dyn std::error::Error>> {
        let interval = RepeatInterval::new(45)?;
        assert_eq!(interval.as_seconds(), 45);
        Ok(())
    }

    #[test]
    fn repeat_interval_default() {
        let interval = RepeatInterval::default();
        assert_eq!(interval.as_seconds(), 0);
    }
}
