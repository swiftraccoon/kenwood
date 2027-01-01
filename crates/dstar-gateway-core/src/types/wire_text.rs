//! Text in the fields of a packet: written into them and read back.

use std::fmt;

use super::TextFieldError;

/// A received field is no text: it has a byte that is not printable ASCII.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("byte {byte:#04X} at offset {index} is not printable ASCII")]
pub struct WireTextError {
    /// Position of the first such byte, counted from 0.
    pub index: usize,
    /// The byte.
    pub byte: u8,
}

/// First byte that is not printable ASCII, with its position.
fn first_unprintable(bytes: &[u8]) -> Option<(usize, u8)> {
    bytes
        .iter()
        .copied()
        .enumerate()
        .find(|(_, byte)| !(b' '..=b'~').contains(byte))
}

/// Field that holds `text`, filled up with spaces.
///
/// Spaces at the end of the text do not count towards its length.
///
/// # Errors
///
/// [`TextFieldError::TooLong`] or [`TextFieldError::NonPrintable`] for text
/// that the field cannot hold.
pub(crate) fn padded<const N: usize>(text: &str) -> Result<[u8; N], TextFieldError> {
    let text = text.trim_end_matches(' ').as_bytes();
    if text.len() > N {
        return Err(TextFieldError::TooLong {
            got: text.len(),
            max: N,
        });
    }
    if let Some((offset, byte)) = first_unprintable(text) {
        return Err(TextFieldError::NonPrintable { offset, byte });
    }
    let mut field = [b' '; N];
    for (place, byte) in field.iter_mut().zip(text) {
        *place = *byte;
    }
    Ok(field)
}

/// Text of a field without the spaces at its end.
///
/// # Errors
///
/// [`WireTextError`] for the first byte that is not printable ASCII.
pub(crate) fn trimmed_printable_ascii(bytes: &[u8]) -> Result<&str, WireTextError> {
    if let Some((index, byte)) = first_unprintable(bytes) {
        return Err(WireTextError { index, byte });
    }
    let Ok(text) = str::from_utf8(bytes) else {
        unreachable!("printable ASCII is valid UTF-8");
    };
    Ok(text.trim_end_matches(' '))
}

/// Display form of a field: its text, or its bytes if they are no text.
pub(crate) fn write_field(bytes: &[u8], formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    if let Ok(text) = trimmed_printable_ascii(bytes) {
        return formatter.write_str(text);
    }
    formatter.write_str("<invalid wire bytes:")?;
    for byte in bytes {
        write!(formatter, " {byte:02X}")?;
    }
    formatter.write_str(">")
}

/// Debug form of a field in the type `name`: its text, or all its bytes if they
/// are no text.
pub(crate) fn debug_field(
    name: &str,
    bytes: &[u8],
    formatter: &mut fmt::Formatter<'_>,
) -> fmt::Result {
    let mut form = formatter.debug_tuple(name);
    if let Ok(text) = trimmed_printable_ascii(bytes) {
        form.field(&text).finish()
    } else {
        let bytes = bytes.escape_ascii();
        form.field(&format_args!("b\"{bytes}\"")).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_fills_its_field_up_with_spaces() {
        for (text, field) in [
            ("AB", *b"AB  "),
            ("A B     ", *b"A B "),
            ("ABCD", *b"ABCD"),
            ("", *b"    "),
        ] {
            assert_eq!(padded(text), Ok(field), "{text:?}");
        }
    }

    #[test]
    fn space_and_tilde_are_the_first_and_the_last_printable_character() {
        for (bytes, unprintable) in [
            (b" ~", None),
            (b" \x1F", Some((1, 0x1F))),
            (b"~\x7F", Some((1, 0x7F))),
        ] {
            assert_eq!(first_unprintable(bytes), unprintable, "{bytes:?}");
        }
    }

    #[test]
    fn text_that_does_not_fit_tells_why() {
        for (text, error) in [
            ("ABCDE", TextFieldError::TooLong { got: 5, max: 4 }),
            (
                "A\n",
                TextFieldError::NonPrintable {
                    offset: 1,
                    byte: b'\n',
                },
            ),
            (
                "\u{e9}",
                TextFieldError::NonPrintable {
                    offset: 0,
                    byte: 0xC3,
                },
            ),
        ] {
            assert_eq!(padded::<4>(text), Err(error), "{text:?}");
        }
    }

    #[test]
    fn returns_text_without_trailing_padding() {
        assert_eq!(trimmed_printable_ascii(b"A B   "), Ok("A B"));
    }

    #[test]
    fn preserves_leading_and_interior_spaces() {
        assert_eq!(trimmed_printable_ascii(b" A B "), Ok(" A B"));
    }

    #[test]
    fn reports_the_exact_invalid_byte() {
        assert_eq!(
            trimmed_printable_ascii(&[b'A', 0x80, b'B']),
            Err(WireTextError {
                index: 1,
                byte: 0x80,
            })
        );
    }

    #[test]
    fn rejects_ascii_control_bytes() {
        assert_eq!(
            trimmed_printable_ascii(b"A\n"),
            Err(WireTextError {
                index: 1,
                byte: b'\n',
            })
        );
    }

    #[test]
    fn a_field_displays_its_text_or_else_every_byte() {
        let display = |bytes| fmt::from_fn(move |formatter| write_field(bytes, formatter));
        assert_eq!(display(b"A B ").to_string(), "A B", "text");
        assert_eq!(
            display(b"A\x80 ").to_string(),
            "<invalid wire bytes: 41 80 20>",
            "no text"
        );
    }

    #[test]
    fn the_debug_form_has_the_text_or_else_every_byte() {
        for (bytes, form) in [
            (b"A B ", r#"Name("A B")"#),
            (b"    ", r#"Name("")"#),
            (b"A\x80\" ", r#"Name(b"A\x80\" ")"#),
        ] {
            let debug = fmt::from_fn(|formatter| debug_field("Name", bytes, formatter));
            assert_eq!(format!("{debug}"), form, "{bytes:?}");
        }
    }
}
