use proptest::prelude::*;

use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The content of the format part of a recording.
const FORMAT: [u8; 16] = [1, 0, 1, 0, 0x80, 0x3E, 0, 0, 0, 0x7D, 0, 0, 2, 0, 16, 0];

/// A part of a file, with the byte that follows an odd length.
fn part(name: &str, content: &[u8]) -> Vec<u8> {
    let length = u32::try_from(content.len()).unwrap_or(u32::MAX);
    let end = vec![0; content.len() % 2];
    [name.as_bytes(), &length.to_le_bytes(), content, &end].concat()
}

/// A WAV file that says its right length.
fn file(parts: &[Vec<u8>]) -> Vec<u8> {
    let parts = parts.concat();
    let length = u32::try_from(parts.len() + 4).unwrap_or(u32::MAX);
    [b"RIFF", &length.to_le_bytes()[..], b"WAVE", &parts].concat()
}

/// A recording with these bytes as its samples.
fn recording(sound: &[u8]) -> Vec<u8> {
    file(&[part("fmt ", &FORMAT), part("data", sound)])
}

/// `bytes` with others from `at` on.
fn with(mut bytes: Vec<u8>, at: usize, others: &[u8]) -> Vec<u8> {
    let places = bytes.iter_mut().skip(at).zip(others);
    places.for_each(|(byte, other)| *byte = *other);
    bytes
}

fn damaged(offset: usize, problem: &'static str) -> RecordingError {
    RecordingError::Damaged { offset, problem }
}

#[test]
fn a_recording_has_samples_and_a_length() -> TestResult {
    let file = recording(&[1, 0, 0xFF, 0xFF, 0, 0x80]);
    let recording = Recording::parse(&file)?;
    assert_eq!(
        recording.samples().collect::<Vec<_>>(),
        [1, -1, i16::MIN],
        "low byte first"
    );
    assert_eq!(recording.samples().len(), 3, "their number is known");
    assert_eq!(
        recording.duration(),
        Duration::from_nanos(187_500),
        "3 of 16,000"
    );
    Ok(())
}

#[test]
fn a_length_is_exact() -> TestResult {
    for (samples, duration) in [
        (0, Duration::ZERO),
        (16_000, Duration::from_secs(1)),
        (24_001, Duration::from_nanos(1_500_062_500)),
        (4_800_000, Duration::from_mins(5)),
    ] {
        let file = recording(&vec![0; 2 * samples]);
        assert_eq!(
            Recording::parse(&file)?.duration(),
            duration,
            "{samples} samples"
        );
    }
    Ok(())
}

#[test]
fn another_kind_of_file_is_refused() {
    let whole = recording(&[0; 4]);
    for (why, file) in [
        ("nothing", Vec::new()),
        ("the first letters alone", b"RIFF".to_vec()),
        ("another first word", with(whole.clone(), 0, b"XXXX")),
        ("another kind of RIFF file", with(whole, 8, b"AVI ")),
    ] {
        assert_eq!(
            Recording::parse(&file),
            Err(RecordingError::NotWav),
            "{why}"
        );
    }
}

#[test]
fn a_file_has_the_length_that_it_says() {
    let mut longer = recording(&[0; 4]);
    longer.push(0);
    assert_eq!(
        Recording::parse(&longer),
        Err(RecordingError::Length {
            expected: 48,
            found: 49
        }),
        "a byte too many"
    );
    let shorter = recording(&[0; 4]);
    let shorter = shorter.get(..46).unwrap_or_default();
    assert_eq!(
        Recording::parse(shorter),
        Err(RecordingError::Length {
            expected: 48,
            found: 46
        }),
        "the end is missing"
    );
}

#[test]
fn a_damaged_part_is_named_by_its_place() {
    let format = part("fmt ", &FORMAT);
    let sound = part("data", &[0; 4]);
    let odd = part("JUNK", &[0xA5]);
    let (_, unfilled) = odd.split_last().unwrap_or((&0, &[]));
    for (why, parts, error) in [
        (
            "a name alone",
            vec![format.clone(), sound.clone(), b"JUNK".to_vec()],
            damaged(48, "is cut"),
        ),
        (
            "no byte behind an odd length",
            vec![format.clone(), sound.clone(), unfilled.to_vec()],
            damaged(48, "is cut"),
        ),
        (
            "sound that is longer than the file",
            vec![
                format.clone(),
                with(sound.clone(), 4, &u32::MAX.to_le_bytes()),
            ],
            damaged(36, "is cut"),
        ),
        (
            "half a sample",
            vec![format.clone(), part("data", &[0; 3])],
            damaged(36, "ends within a sample"),
        ),
        (
            "two formats",
            vec![format.clone(), sound.clone(), format.clone()],
            damaged(48, "is there twice"),
        ),
        (
            "two sounds",
            vec![format.clone(), sound.clone(), sound.clone()],
            damaged(48, "is there twice"),
        ),
        (
            "a short format",
            vec![part("fmt ", &FORMAT[..14]), sound.clone()],
            damaged(12, "is too short for a format"),
        ),
        (
            "samples of 4 bytes",
            vec![
                part("fmt ", &with(FORMAT.to_vec(), 12, &[4])),
                sound.clone(),
            ],
            damaged(12, "contradicts itself"),
        ),
        (
            "31,999 bytes per second",
            vec![
                part("fmt ", &with(FORMAT.to_vec(), 8, &[0xFF, 0x7C])),
                sound.clone(),
            ],
            damaged(12, "contradicts itself"),
        ),
        (
            "no format",
            vec![sound],
            RecordingError::Missing { part: "fmt " },
        ),
        (
            "no sound",
            vec![format],
            RecordingError::Missing { part: "data" },
        ),
    ] {
        assert_eq!(Recording::parse(&file(&parts)), Err(error), "{why}");
    }
}

#[test]
fn other_parts_are_passed_over() -> TestResult {
    let file = file(&[
        part("LIST", &[1, 2, 3]),
        part("fmt ", &[&FORMAT[..], &[0, 0]].concat()),
        part("JUNK", &[]),
        part("data", &[7, 0]),
        part("id3 ", &[0xA5]),
    ]);
    let samples: Vec<i16> = Recording::parse(&file)?.samples().collect();
    assert_eq!(samples, [7], "the sound is found between them");
    Ok(())
}

#[test]
fn sound_in_another_form_is_refused() {
    let format = |format, channels, sample_rate: u32, bits_per_sample: u16| {
        let bytes = bits_per_sample / 8 * channels;
        let per_second = sample_rate * u32::from(bytes);
        let numbers = [
            u32::from(format) | u32::from(channels) << 16,
            sample_rate,
            per_second,
            u32::from(bytes) | u32::from(bits_per_sample) << 16,
        ];
        let error = RecordingError::Format {
            format,
            channels,
            sample_rate,
            bits_per_sample,
        };
        (numbers.map(u32::to_le_bytes).concat(), error)
    };
    for (content, error) in [
        format(3, 1, 16_000, 16),
        format(1, 2, 16_000, 16),
        format(1, 1, 44_100, 16),
        format(1, 1, 16_000, 8),
    ] {
        let file = file(&[part("fmt ", &content), part("data", &[0; 4])]);
        assert_eq!(Recording::parse(&file), Err(error), "{error}");
    }
}

proptest! {
    #[test]
    fn no_file_ends_the_program(
        parts in proptest::collection::vec(any::<u8>(), 0..80),
        at in 0_usize..60,
        others in proptest::collection::vec(any::<u8>(), 0..6),
    ) {
        let _unknown = Recording::parse(&file(&[parts]));
        let _changed = Recording::parse(&with(recording(&[0; 8]), at, &others));
    }
}
