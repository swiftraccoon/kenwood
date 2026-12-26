//! The names that errors have for commands, values, settings and steps.

// Each name has one spelling, which `as_str` returns and `Display` writes.
macro_rules! labels {
    ($(#[$doc:meta])* $name:ident { $($(#[$variant_doc:meta])* $variant:ident => $label:literal,)* }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name {
            $($(#[$variant_doc])* $variant,)*
        }

        impl $name {
            /// The name as messages have it.
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $label,)* }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.pad(self.as_str())
            }
        }
    };
    // The last variant holds its name.
    (
        $(#[$doc:meta])* $name:ident { $($(#[$variant_doc:meta])* $variant:ident => $label:literal,)* }
        $(#[$other_doc:meta])* $other:ident($other_name:ty)
    ) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name {
            $($(#[$variant_doc])* $variant,)*
            $(#[$other_doc])*
            $other($other_name),
        }

        impl $name {
            /// The name as messages have it.
            #[must_use]
            pub const fn as_str(&self) -> &str {
                match self {
                    $(Self::$variant => $label,)*
                    Self::$other(name) => name.as_str(),
                }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.pad(self.as_str())
            }
        }
    };
}

labels! {
    /// A command, in an error. Its name is the two characters that it begins with.
    CommandName {
        /// The model.
        Id => "ID",
        /// The firmware version.
        Fv => "FV",
        /// The type of the radio.
        Ty => "TY",
        /// The serial number.
        Ae => "AE",
        /// Whether the radio is switched on.
        Ps => "PS",
        /// The clock.
        Rt => "RT",
        /// The mode of a band.
        Md => "MD",
        /// DV Gateway Mode.
        Gw => "GW",
        /// The frequency of a band.
        Fq => "FQ",
        /// What a band is tuned to, with all that belongs to it.
        Fo => "FO",
        /// The transmit power of a band.
        Pc => "PC",
        /// Whether a band is in VFO, Memory, CALL or DR mode.
        Vm => "VM",
        /// The squelch level of a band.
        Sq => "SQ",
        /// The signal strength of a band.
        Sm => "SM",
        /// Whether the squelch of a band is open.
        By => "BY",
        /// The attenuator of a band.
        Ra => "RA",
        /// The step size of a band.
        Sf => "SF",
        /// The highest audio frequency in AM.
        Sh => "SH",
        /// Steps up.
        Up => "UP",
        /// Steps down.
        Dw => "DW",
        /// The channel that a band is on.
        Mr => "MR",
        /// A stored channel.
        Me => "ME",
        /// One of the six callsigns MY for D-STAR.
        Dc => "DC",
        /// The control band and the PTT band.
        Bc => "BC",
        /// Whether the panel shows both bands.
        Dl => "DL",
        /// Which of the six callsigns MY is in use.
        Ds => "DS",
        /// The light of the panel.
        Lc => "LC",
        /// The position that APRS transmits.
        Ms => "MS",
        /// The speed of packet data for APRS.
        As => "AS",
        /// What makes the radio transmit an APRS beacon.
        Pt => "PT",
        /// What the TNC does.
        Tn => "TN",
        /// The VOX delay.
        Vd => "VD",
        /// The VOX gain.
        Vg => "VG",
        /// Whether VOX is on.
        Vx => "VX",
        /// Whether the GPS receiver is on.
        Gp => "GP",
        /// The sentences of the GPS receiver.
        Gs => "GS",
        /// Whether Bluetooth is on.
        Bt => "BT",
        /// Whether the microSD card can be used.
        Sd => "SD",
        /// The callsign that APRS transmits.
        Cs => "CS",
        /// Begin to transmit.
        Tx => "TX",
        /// Stop transmitting.
        Rx => "RX",
        /// Transmit an APRS beacon.
        Be => "BE",
        /// The band of the DATA connector.
        Eb => "EB",
        /// The speed of the DATA connector.
        Es => "ES",
        /// The volume of a band.
        Ag => "AG",
        /// Reset the radio.
        Sr => "SR",
        /// The first five bytes of an answer in programming mode.
        McpHeader => "MCP header",
    }
    /// A line that the caller has written, by its first two characters.
    Raw(crate::protocol::line::CatMnemonic)
}

labels! {
    /// A value in a reply, in an error.
    ReplyField {
        /// The band.
        Band => "band",
        /// The mode, the tuning mode or DV Gateway Mode.
        Mode => "mode",
        /// The power, the squelch level or the volume.
        Level => "level",
        /// The firmware version.
        Version => "version",
        /// The type of the radio.
        RadioType => "radio_type",
        /// The serial number.
        SerialInformation => "serial_information",
        /// Whether the radio is switched on.
        Power => "power",
        /// The date and the time.
        Clock => "clock",
        /// The frequency.
        Frequency => "frequency",
        /// The receive frequency.
        ReceiveFrequency => "receive_frequency",
        /// The offset, or the transmit frequency.
        Transmit => "transmit",
        /// The step size for receiving.
        ReceiveStep => "receive_step",
        /// The step size for transmitting.
        TransmitStep => "transmit_step",
        /// The flag for the tone.
        Tone => "tone",
        /// The flag for CTCSS.
        Ctcss => "ctcss",
        /// The flag for DCS.
        Dcs => "dcs",
        /// The four flags for tones together.
        ToneMode => "tone_mode",
        /// The flag for the cross tone, or its kind.
        CrossTone => "cross_tone",
        /// The flag for reverse.
        Reverse => "reverse",
        /// The direction of the shift.
        Shift => "shift",
        /// The number of the tone.
        ToneCode => "tone_code",
        /// The number of the CTCSS tone.
        CtcssCode => "ctcss_code",
        /// The number of the DCS code.
        DcsCode => "dcs_code",
        /// The callsign URCALL.
        UrCall => "ur_call",
        /// The kind of digital squelch.
        DigitalSquelch => "digital_squelch",
        /// The digital code.
        DigitalCode => "digital_code",
        /// The channel, or the address of a page.
        Address => "address",
        /// The flag for split.
        Split => "split",
        /// The flag for scan lockout.
        ScanLockout => "scan_lockout",
        /// The signal strength.
        Reading => "reading",
        /// Whether the squelch is open.
        Busy => "busy",
        /// Whether something is on.
        Enabled => "enabled",
        /// The step size.
        Step => "step",
        /// The first value of `SH`, which is always 0.
        Filter => "filter",
        /// The highest audio frequency.
        Cut => "cut",
        /// All that follows the command.
        Payload => "payload",
        /// The channel that the band is on.
        Selector => "selector",
        /// Which of the six callsigns MY it is.
        Slot => "slot",
        /// The callsign.
        Callsign => "callsign",
        /// Whether both bands are shown.
        Display => "display",
        /// The setting for the light.
        Control => "control",
        /// Which position it is.
        Selection => "selection",
        /// The speed.
        Rate => "rate",
        /// What makes the radio transmit a beacon.
        Method => "method",
        /// The VOX delay.
        Delay => "delay",
        /// The VOX gain.
        Gain => "gain",
        /// Whether VOX is on.
        State => "state",
        /// Whether the GPS receiver is on.
        Gps => "gps",
        /// Whether its data goes to the computer.
        PcOutput => "pc_output",
        /// The flag for `GGA`.
        Gga => "gga",
        /// The flag for `GLL`.
        Gll => "gll",
        /// The flag for `GSA`.
        Gsa => "gsa",
        /// The flag for `GSV`.
        Gsv => "gsv",
        /// The flag for `RMC`.
        Rmc => "rmc",
        /// The flag for `VTG`.
        Vtg => "vtg",
        /// A page of the memory.
        Page => "page",
    }
}

labels! {
    /// A setting whose number is outside its range, in an error.
    SettingName {
        /// The number of a regular channel.
        MemoryChannel => "memory channel",
        /// The number of a pair of limits for the program scan.
        ProgramScanIndex => "program scan index",
        /// The number of a memory group.
        MemoryGroup => "memory group",
        /// The number of a weather channel.
        WeatherChannel => "weather channel",
        /// The number of a frequency range of band B with a step size of its own.
        StepSegment => "step segment",
        /// The number of a callsign MY for Terminal Mode.
        TerminalMyCallsignIndex => "Terminal MY callsign index",
        /// The transmit power.
        PowerLevel => "power level",
        /// The squelch level.
        SquelchLevel => "squelch level",
        /// The highest audio frequency in AM.
        AmHighCut => "AM high cut",
        /// The volume.
        VolumeLevel => "volume level",
        /// The VOX delay.
        VoxDelay => "VOX delay",
        /// The VOX gain.
        VoxGain => "VOX gain",
        /// The setting for the light of the panel.
        BacklightControl => "backlight control",
        /// Whether the panel shows both bands.
        BandDisplay => "band display",
        /// The position that APRS transmits.
        MyPositionSelection => "my position selection",
        /// Which of the six callsigns MY for D-STAR it is.
        DstarCallsignSlot => "D-STAR callsign slot",
        /// The speed of packet data.
        PacketDataRate => "packet data rate",
        /// What makes the radio transmit a beacon.
        BeaconMethod => "beacon method",
        /// The year.
        ClockYear => "clock year",
        /// The month.
        ClockMonth => "clock month",
        /// The day.
        ClockDay => "clock day",
        /// The hour.
        ClockHour => "clock hour",
        /// The minute.
        ClockMinute => "clock minute",
        /// The second.
        ClockSecond => "clock second",
        /// The tuning mode: VFO, Memory, CALL or DR.
        TuningMode => "tuning mode",
        /// The number of steps.
        StepCount => "step count",
        /// The direction of the shift.
        ShiftDirection => "shift direction",
        /// The place of a channel in the memory.
        PhysicalChannel => "physical channel",
        /// The number for the D-STAR route of a stored channel.
        RouteField => "route field",
        /// The band code of a stored channel.
        BandCode => "band code",
        /// The flag for scan lockout.
        ScanLockout => "scan lockout flag",
        /// The number of a tone.
        ToneCode => "tone code",
        /// The number of a DCS code.
        DcsCode => "DCS code",
        /// The kind of cross tone.
        CrossTone => "cross tone field",
        /// The kind of digital squelch.
        DigitalSquelch => "digital squelch",
        /// The digital code.
        DigitalCode => "digital code",
        /// The minutes of a position.
        PositionMinutes => "position minutes",
        /// The fraction of the minutes of a position.
        PositionMinuteFraction => "position minute fraction",
        /// The degrees of a latitude.
        LatitudeDegrees => "latitude degrees",
        /// The degrees of a longitude.
        LongitudeDegrees => "longitude degrees",
    }
}

labels! {
    /// What the radio confirms in programming mode, in an error.
    AckStage {
        /// The end of programming mode.
        Exit => "MCP exit",
        /// A page that was read.
        PageRead => "MCP page read",
        /// A page that was written.
        PageWrite => "MCP page write",
        /// A page that was filled with one byte.
        PageFill => "MCP page fill",
        /// A page that was written for a [text field](crate::radio::text_field_update).
        TextFieldWrite => "text field page write",
    }
}

/// What took too long, in an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimeoutOperation {
    /// The reply to a command.
    Command(CommandName),
    /// Sending bytes.
    SerialWrite,
    /// The reply to the command that begins programming mode.
    ProgrammingEntry,
    /// The first five bytes of the answer with a page.
    McpReadHeader,
    /// The bytes of a page.
    McpPageData,
    /// The one byte that stands for a whole page.
    McpFillByte,
    /// The byte that confirms something.
    Acknowledgement(AckStage),
}

impl std::fmt::Display for TimeoutOperation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Command(command) => command.fmt(formatter),
            Self::SerialWrite => formatter.pad("serial write"),
            Self::ProgrammingEntry => formatter.pad("programming mode entry"),
            Self::McpReadHeader => formatter.pad("MCP read header"),
            Self::McpPageData => formatter.pad("MCP page data"),
            Self::McpFillByte => formatter.pad("MCP fill byte"),
            Self::Acknowledgement(stage) => stage.fmt(formatter),
        }
    }
}

labels! {
    /// What was written when it failed, in an error.
    McpWriteOperation {
        /// Pages, by
        /// [`McpSession::compare_exchange_pages`](crate::radio::McpSession::compare_exchange_pages)
        /// or one of its forms for a plan.
        CompareExchange => "page compare-and-exchange",
    }
}

impl super::ProtocolError {
    /// Whether the radio refused a request in programming mode with
    /// [`NAK`](crate::protocol::mcp::NAK).
    #[must_use]
    pub const fn is_nak(&self) -> bool {
        matches!(self, Self::MissingAck { byte, .. } if *byte == crate::protocol::mcp::NAK)
    }
}

/// What is wrong with a value in a reply.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ReplyFieldError {
    /// It is no number, or one that is too large.
    #[error("{0}")]
    Integer(#[from] std::num::ParseIntError),
    /// Its type does not take it.
    #[error("{0}")]
    Validation(#[from] super::ValidationError),
    /// It is a number with a sign or with leading zeros.
    #[error("noncanonical decimal value {value:?}")]
    NoncanonicalDecimal {
        /// The text.
        value: String,
    },
    /// It is not a number with the right count of digits.
    #[error("expected exactly {width} decimal digits, got {value:?}")]
    DecimalWidth {
        /// How many digits it must have.
        width: usize,
        /// The text.
        value: String,
    },
    /// It is neither `0` nor `1`.
    #[error("expected 0 or 1, got {value:?}")]
    Boolean {
        /// The text.
        value: String,
    },
    /// The first value of `SH` is not `0`.
    #[error("expected filter index 0, got {value:?}")]
    FilterIndex {
        /// The text.
        value: String,
    },
    /// The reply has a value, but this command has none.
    #[error("expected a bare acknowledgement, got {value:?}")]
    UnexpectedPayload {
        /// The value.
        value: String,
    },
    /// A channel has the flag for split and an offset, or a transmit frequency
    /// without the flag.
    #[error("transmit field and split flag disagree")]
    SplitConflict,
}
