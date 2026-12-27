//! What can be typed during `dstar start`, besides the words that end it.

use std::error::Error;

use dstar_station::Reflector;

/// A change of the link.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum LinkChange {
    /// `link REF030C`: link to this reflector instead. Its address can follow.
    To(Reflector),
    /// `unlink`: end the link.
    End,
}

impl LinkChange {
    /// Read a line. The words can have any letter case.
    pub(super) fn read(line: &str) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let mut words = line.split_whitespace();
        let command = words.next().unwrap_or_default().to_ascii_lowercase();
        let arguments: Vec<&str> = words.collect();
        match (command.as_str(), arguments.as_slice()) {
            ("unlink", []) => Ok(Self::End),
            ("link", [reflector]) => Ok(Self::To(reflector.parse()?)),
            ("link", [reflector, address]) => {
                let reflector: Reflector = reflector.parse()?;
                Ok(Self::To(reflector.at(address.parse()?)))
            }
            _ => Err(
                "type link REF030C to link to that reflector, unlink to end the link, or stop to \
                 end all of this"
                    .into(),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reflector_can_have_an_address() -> Result<(), Box<dyn Error + Send + Sync>> {
        for (line, reflector, endpoint) in [
            (
                "link REF030C",
                "REF030C",
                Some("ref030.dstargateway.org:20001"),
            ),
            (" Link b:xrf012a ", "B:XRF012A", None),
            (
                "link XRF012A xrf012.example.org",
                "XRF012A",
                Some("xrf012.example.org:30001"),
            ),
        ] {
            let LinkChange::To(read) = LinkChange::read(line)? else {
                return Err(format!("{line:?} is a link").into());
            };
            assert_eq!(read.to_string(), reflector, "{line:?}");
            let listens = read.endpoint().map(|endpoint| endpoint.to_string());
            assert_eq!(listens.as_deref(), endpoint, "{line:?}");
        }
        assert_eq!(LinkChange::read("UNLINK\r")?, LinkChange::End);
        Ok(())
    }

    #[test]
    fn other_lines_are_answered_with_what_can_be_typed() {
        for (line, answer) in [
            ("link", "type link REF030C"),
            ("unlink REF030C", "type link REF030C"),
            ("hello", "type link REF030C"),
            ("link XRF012A a b", "type link REF030C"),
            ("link REF030", "such as REF030C or XRF012A"),
        ] {
            let refused = LinkChange::read(line).map_err(|error| error.to_string());
            assert!(
                refused.as_ref().is_err_and(|error| error.contains(answer)),
                "{line:?}: {refused:?}"
            );
        }
        let refused = LinkChange::read("link XRF012A a:0");
        assert!(refused.is_err(), "no address: {refused:?}");
    }
}
