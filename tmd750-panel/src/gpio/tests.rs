use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn a_chip_has_a_number_a_label_and_lines() -> TestResult {
    let labels = [
        "GPIOA", "GPIOB", "GPIOC", "GPIOD", "GPIOE", "GPIOF", "GPIOG", "GPIOH", "GPIOI", "GPIOZ",
    ];
    let line_counts = [16, 16, 16, 16, 16, 16, 16, 16, 12, 8];
    assert_eq!(Chip::ALL.len(), labels.len(), "number of chips");
    for ((number, label), lines) in (0_u8..).zip(labels).zip(line_counts) {
        let chip: Chip = label.parse()?;
        assert_eq!(chip.number(), number, "number of {label}");
        assert_eq!(chip.device(), format!("/dev/gpiochip{number}"), "{label}");
        assert_eq!(chip.line_count(), lines, "lines of {label}");
    }
    Ok(())
}

#[test]
fn a_line_is_one_of_its_chip() -> TestResult {
    for &chip in Chip::ALL {
        let last = chip.line_count() - 1;
        assert_eq!(Line::new(chip, last)?.offset(), last, "last line of {chip}");
        assert_eq!(
            Line::new(chip, last + 1),
            Err(Error::OutOfRange {
                field: "GPIO line",
                value: i64::from(last) + 1,
                minimum: 0,
                maximum: i64::from(last),
            }),
            "line after the last one of {chip}"
        );
    }
    Ok(())
}

#[test]
fn the_lines_of_the_receiver_have_pins() -> TestResult {
    assert_eq!(Line::GNSS_RESET, Line::new(Chip::H, 5)?, "reset line");
    assert_eq!(Line::GNSS_RESET.to_string(), "PH5", "reset pin");
    assert_eq!(Line::GNSS_POWER, Line::new(Chip::Z, 1)?, "power line");
    assert_eq!(Line::GNSS_POWER.to_string(), "PZ1", "power pin");
    Ok(())
}
