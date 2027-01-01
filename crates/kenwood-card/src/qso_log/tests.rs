use super::*;
use crate::error::Error;
use crate::field::FieldValue;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const TH_D75: &str = "TX/RX\tDate\tFrequency\tMode\tMy Latitude\tMy Longitude\tMy Altitude\t\
    RF Power\tS Meter\tCaller\tMemo\tCalled\tRx RPT1\tRx RPT2\tMessage\tRepeater Control\tBK\t\
    EMR\tFast Data\tLatitude\tLongitude\tAltitude\tCourse\tSpeed";
const TM_D750: &str = "TX/RX\tDate\tFrequency\tMode\tMy Latitude\tMy Longitude\tMy Altitude\t\
    RF Power\tS Meter\tCaller\tMemo\tCalled\tRPT1\tRPT2\tMessage\tRepeater Control\tBK\tEMR\t\
    Fast Data\tLatitude\tLongitude\tAltitude\tCourse\tSpeed\t";
const ROW: &str = "TX\t2026/03/30 12:53\t434.320.000\tDV\t12 34.50 N\t98 45.67 W\t40 m\tMID\tS9\t\
    W1AW\tmemo\tCQCQCQ\tN0CALL B\tN0CALL G\tACK\tAuto response\tOff\tOn\t0\t12 34.51 N\t\
    98 45.68 W\t41 m\t270\t5";

#[test]
fn a_row_has_the_values_of_its_cells() -> TestResult {
    for file in [
        format!("{TH_D75}\r\n{ROW}\r\n"),
        format!("{TM_D750}\r\n{ROW}\t\r\n"),
    ] {
        let log = QsoLog::parse(file.as_bytes())?;
        log.check()?;
        let [row] = log.rows() else {
            return Err("one row".into());
        };
        assert_eq!(row.direction.value(), Some(Direction::Sent), "direction");
        let time = row.date.value().ok_or("a time")?;
        assert_eq!(
            (time.year(), time.month(), time.day()),
            (2026, 3, 30),
            "day"
        );
        assert_eq!((time.hour(), time.minute()), (12, 53), "time of day");
        assert_eq!(
            row.frequency.value().map(QsoFrequency::hertz),
            Some(434_320_000),
            "frequency"
        );
        assert_eq!(row.mode.value(), Some(QsoMode::Dv), "mode");
        assert_eq!(row.rf_power.value(), Some(RfPower::Medium), "power");
        assert_eq!(row.fast_data.value(), Some(FastData::Off), "fast data");
        let texts = [
            &row.my_latitude,
            &row.my_longitude,
            &row.my_altitude,
            &row.s_meter,
            &row.caller,
            &row.memo,
            &row.called,
            &row.rpt1,
            &row.rpt2,
            &row.message,
            &row.repeater_control,
            &row.bk,
            &row.emr,
            &row.latitude,
            &row.longitude,
            &row.altitude,
            &row.course,
            &row.speed,
        ];
        assert_eq!(
            texts.map(CardText::as_str),
            [
                "12 34.50 N",
                "98 45.67 W",
                "40 m",
                "S9",
                "W1AW",
                "memo",
                "CQCQCQ",
                "N0CALL B",
                "N0CALL G",
                "ACK",
                "Auto response",
                "Off",
                "On",
                "12 34.51 N",
                "98 45.68 W",
                "41 m",
                "270",
                "5"
            ],
            "every other column is text"
        );
        assert_eq!(
            log.to_bytes()?,
            file.as_bytes(),
            "the file is written as it was read"
        );
    }
    Ok(())
}

#[test]
fn a_new_log_has_the_form_of_its_radio() -> TestResult {
    let file = format!("{TH_D75}\r\n{ROW}\r\n");
    let rows = QsoLog::parse(file.as_bytes())?.into_rows();
    let written = |radio, rows| QsoLog::new(radio, rows).to_bytes();
    assert_eq!(
        written(Radio::ThD75, rows.clone())?,
        file.as_bytes(),
        "TH-D75"
    );
    assert_eq!(
        written(Radio::TmD750, rows)?,
        format!("{TM_D750}\r\n{ROW}\t\r\n").as_bytes(),
        "the lines of a TM-D750 end with a tab"
    );
    for (radio, header) in [(Radio::ThD75, TH_D75), (Radio::TmD750, TM_D750)] {
        let empty = written(radio, Vec::new())?;
        assert_eq!(
            empty,
            format!("{header}\r\n").as_bytes(),
            "{radio:?} without a QSO"
        );
        assert_eq!(QsoLog::parse(&empty)?.rows(), [], "{radio:?} without a QSO");
    }
    Ok(())
}

#[test]
fn every_row_ends_like_the_first() -> TestResult {
    let file = format!("{TM_D750}\r\n{ROW}\r\n{ROW}\r\n");
    let log = QsoLog::parse(file.as_bytes())?;
    assert_eq!(log.rows().len(), 2, "an editor can drop the tabs");
    assert_eq!(log.to_bytes()?, file.as_bytes(), "they do not come back");
    for rows in [
        format!("{ROW}\t\r\n{ROW}\r\n"),
        format!("{ROW}\r\n{ROW}\t\r\n"),
    ] {
        assert_eq!(
            QsoLog::parse(format!("{TM_D750}\r\n{rows}").as_bytes()),
            Err(Error::LineEnd { line: 3 }),
            "but all of them are alike"
        );
    }
    let cell_count = |found| {
        Err(Error::CellCount {
            line: 2,
            expected: 24,
            found,
        })
    };
    for (header, row, result) in [
        (TH_D75, format!("{ROW}\t"), cell_count(25)),
        (TM_D750, format!("{ROW}\t\t"), cell_count(26)),
        (TM_D750, format!("{ROW}\tx"), cell_count(25)),
        (TH_D75, "TX\t2026/03/28 14:30".to_owned(), cell_count(2)),
    ] {
        let log = QsoLog::parse(format!("{header}\r\n{row}\r\n").as_bytes());
        assert_eq!(log.map(|log| log.rows().len()), result, "{row:?}");
    }
    Ok(())
}

#[test]
fn another_header_is_no_qso_log() {
    let mixed = TH_D75.replacen("Rx RPT1", "RPT1", 1);
    let cut = TM_D750.trim_end();
    for header in ["", mixed.as_str(), cut, "wrong"] {
        assert_eq!(
            QsoLog::parse(format!("{header}\r\n").as_bytes()),
            Err(Error::Header {
                file: "QSO log",
                found: header.to_owned()
            }),
            "{header:?}"
        );
    }
    assert_eq!(
        QsoLog::parse(
            format!("{TH_D75}\r\n\u{0}")
                .as_bytes()
                .iter()
                .chain(b"\xFF")
                .copied()
                .collect::<Vec<u8>>()
                .as_slice()
        ),
        Err(Error::Encoding {
            line: 2,
            expected: "UTF-8"
        }),
        "a log is never in Shift-JIS"
    );
}

#[test]
fn an_unknown_value_costs_no_row() -> TestResult {
    for (known, unknown, column) in [
        ("TX\t", "TRANSMIT\t", "TX/RX"),
        ("2026/03/30 12:53", "2026/02/30 12:53", "Date"),
        ("434.320.000", "434.32", "Frequency"),
        ("\tDV\t", "\tAM\t", "Mode"),
        ("\tMID\t", "\t\t", "RF Power"),
        ("\tOn\t0\t", "\tOn\t2\t", "Fast Data"),
    ] {
        let file = format!("{TH_D75}\r\n{}\r\n", ROW.replacen(known, unknown, 1));
        let log = QsoLog::parse(file.as_bytes())?;
        let columns: Vec<_> = log
            .unrecognized()
            .map(|cell| (cell.line, cell.column))
            .collect();
        assert_eq!(columns, [(2, column)], "{unknown:?}");
        assert_eq!(log.to_bytes()?, file.as_bytes(), "{unknown:?} is kept");
    }
    Ok(())
}

#[test]
fn narrow_fm_has_two_spellings() -> TestResult {
    for text in ["FM-N", "NFM"] {
        let row = ROW.replacen("\tDV\t", &format!("\t{text}\t"), 1);
        for file in [
            format!("{TH_D75}\r\n{row}\r\n"),
            format!("{TM_D750}\r\n{row}\t\r\n"),
        ] {
            let log = QsoLog::parse(file.as_bytes())?;
            log.check()?;
            let modes: Vec<_> = log.rows().iter().map(|row| row.mode.value()).collect();
            assert_eq!(modes, [Some(QsoMode::FmNarrow)], "{text}");
            assert_eq!(log.to_bytes()?, file.as_bytes(), "{text} is kept");
        }
    }
    Ok(())
}

/// Check every value of a column, and texts that it cannot have.
fn spellings<T: FieldValue + PartialEq + fmt::Debug>(all: &[T], texts: &[&str], others: &[&str]) {
    let written: Vec<String> = all.iter().map(ToString::to_string).collect();
    assert_eq!(written, texts, "how the values are written");
    for (value, text) in all.iter().zip(texts) {
        assert_eq!(text.parse().as_ref(), Ok(value), "{text}");
    }
    for text in others {
        assert_eq!(text.parse::<T>().ok(), None, "{text:?}");
    }
}

#[test]
fn a_column_has_only_the_texts_of_the_radio() {
    spellings(Direction::ALL, &["TX", "RX"], &["", "Tx", "TRANSMIT"]);
    spellings(
        QsoMode::ALL,
        &["DV", "FM", "FM-N"],
        &["", "AM", "FMN", "FM-NFM", "nfm", "dv"],
    );
    spellings(
        RfPower::ALL,
        &["S-LOW", "LOW1", "LOW2", "MID", "HIGH"],
        &["", "High", "Mid", "LOW"],
    );
    spellings(FastData::ALL, &["0", "1"], &["", "false", "2"]);
}

#[test]
fn a_time_is_one_of_the_calendar() -> TestResult {
    for text in [
        "2024/02/29 23:59",
        "2000/02/29 00:00",
        "2026/12/31 00:00",
        "0001/01/01 00:00",
        "9999/04/30 12:30",
    ] {
        let time: QsoTime = text.parse()?;
        assert_eq!(time.to_string(), text, "it is written as it was read");
    }
    for text in [
        "",
        "2023/02/29 23:59",
        "1900/02/29 00:00",
        "2026/04/31 00:00",
        "2026/13/01 00:00",
        "2026/00/01 00:00",
        "2026/01/00 00:00",
        "0000/01/01 00:00",
        "2026/01/01 24:00",
        "2026/01/01 23:60",
        "2026/1/01 00:00",
        "2026/01/1 00:00",
        "2026-01-01 00:00",
        "2026/01/01T00:00",
        "2026/01/01 00:00:00",
        "2026/01/01  0:00",
        "02026/01/01 00:00",
        "+026/01/01 00:00",
    ] {
        assert!(text.parse::<QsoTime>().is_err(), "{text:?}");
    }
    let (early, late): (QsoTime, QsoTime) =
        ("2025/12/31 23:59".parse()?, "2026/01/01 00:00".parse()?);
    assert!(early < late, "times are in order");
    Ok(())
}

#[test]
fn a_frequency_has_three_groups_of_three_digits() -> TestResult {
    for (text, hertz) in [
        ("439.310.125", 439_310_125),
        ("000.000.000", 0),
        ("001.810.005", 1_810_005),
        ("999.999.999", 999_999_999),
    ] {
        let frequency = QsoFrequency::from_hertz(hertz)?;
        assert_eq!(text.parse(), Ok(frequency), "{text}");
        assert_eq!(frequency.to_string(), text, "{hertz} Hz");
        assert_eq!(frequency.hertz(), hertz, "{text}");
    }
    for text in [
        "",
        "439.31.000",
        "0439.310.000",
        "439310000",
        "439.310",
        "439.310.00A",
        "439.310.000.000",
        "439.310.+00",
    ] {
        assert!(text.parse::<QsoFrequency>().is_err(), "{text:?}");
    }
    assert!(
        QsoFrequency::from_hertz(1_000_000_000).is_err(),
        "no room for 1 GHz"
    );
    Ok(())
}
