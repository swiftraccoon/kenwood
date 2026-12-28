//! The words that reports use for values of the library.
//!
//! Other programs read them. They do not follow the `Display` of a type, and a
//! change of one raises the `format_version` of its report.

use kenwood_tmd750::memory::repeater_list::{RepeaterListKind, RepeaterMode, RepeaterShift};
use kenwood_tmd750::types::RadioModel;

pub(crate) const fn model(value: RadioModel) -> &'static str {
    match value {
        RadioModel::TmD750 => "TM-D750",
    }
}

pub(crate) const fn repeater_list(value: RepeaterListKind) -> &'static str {
    match value {
        RepeaterListKind::Repeater => "repeater",
        RepeaterListKind::Hotspot => "hotspot",
    }
}

pub(crate) const fn repeater_shift(value: RepeaterShift) -> &'static str {
    match value {
        RepeaterShift::Off => "off",
        RepeaterShift::Minus => "minus",
        RepeaterShift::Plus => "plus",
    }
}

pub(crate) const fn repeater_mode(value: RepeaterMode) -> &'static str {
    match value {
        RepeaterMode::Digital => "dv",
        RepeaterMode::Fm => "fm",
        RepeaterMode::FmNarrow => "nfm",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_labels_preserve_every_closed_spelling() {
        assert_eq!(model(RadioModel::TmD750), "TM-D750");
        assert_eq!(repeater_list(RepeaterListKind::Repeater), "repeater");
        assert_eq!(repeater_list(RepeaterListKind::Hotspot), "hotspot");
        assert_eq!(repeater_shift(RepeaterShift::Off), "off");
        assert_eq!(repeater_shift(RepeaterShift::Minus), "minus");
        assert_eq!(repeater_shift(RepeaterShift::Plus), "plus");
        assert_eq!(repeater_mode(RepeaterMode::Digital), "dv");
        assert_eq!(repeater_mode(RepeaterMode::Fm), "fm");
        assert_eq!(repeater_mode(RepeaterMode::FmNarrow), "nfm");
    }
}
