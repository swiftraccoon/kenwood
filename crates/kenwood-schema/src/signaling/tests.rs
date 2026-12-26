use super::*;

/// The tones as text, in hertz.
const PRINTED_TONES: &str = "\
    67.0 69.3 71.9 74.4 77.0 79.7 82.5 85.4 88.5 91.5 \
    94.8 97.4 100.0 103.5 107.2 110.9 114.8 118.8 123.0 127.3 \
    131.8 136.5 141.3 146.2 151.4 156.7 159.8 162.2 165.5 167.9 \
    171.3 173.8 177.3 179.9 183.5 186.2 189.9 192.8 196.6 199.5 \
    203.5 206.5 210.7 218.1 225.7 229.1 233.6 241.8 250.3 254.1";

/// The codes as text, without the letter `D`.
const PRINTED_CODES: &str = "\
    023 025 026 031 032 036 043 047 051 053 054 065 071 072 073 074 \
    114 115 116 122 125 131 132 134 143 145 152 155 156 162 165 172 174 \
    205 212 223 225 226 243 244 245 246 251 252 255 261 263 265 266 271 274 \
    306 311 315 325 331 332 343 346 351 356 364 365 371 \
    411 412 413 423 431 432 445 446 452 454 455 462 464 465 466 \
    503 506 516 523 526 532 546 565 606 612 624 627 631 632 654 662 664 \
    703 712 723 731 732 734 743 754";

#[test]
fn every_tone_prints_as_expected() {
    let tones = CTCSS_DECIHERTZ.map(|tone| format!("{}.{}", tone / 10, tone % 10));
    assert_eq!(tones.join(" "), PRINTED_TONES, "tone table");
}

#[test]
fn every_dcs_code_prints_as_expected() {
    let codes = DCS_CODES.map(|code| format!("{code:03}"));
    assert_eq!(codes.join(" "), PRINTED_CODES, "DCS table");
}

#[test]
fn tables_hold_ascending_values() {
    assert!(
        CTCSS_DECIHERTZ.is_sorted_by(|left, right| left < right),
        "a tone is out of order or repeated"
    );
    assert!(
        DCS_CODES.is_sorted_by(|left, right| left < right),
        "a DCS code is out of order or repeated"
    );
}

#[test]
fn dcs_codes_have_octal_digits() {
    for code in DCS_CODES {
        assert!(
            format!("{code:03}").bytes().all(|digit| digit < b'8'),
            "{code}"
        );
    }
}

#[test]
fn lookups_end_with_the_tables() {
    for index in 0..=u8::MAX {
        let place = usize::from(index);
        assert_eq!(
            ctcss_decihertz(index),
            CTCSS_DECIHERTZ.get(place).copied(),
            "tone {index}"
        );
        assert_eq!(
            dcs_code(index),
            DCS_CODES.get(place).copied(),
            "code {index}"
        );
    }
}
