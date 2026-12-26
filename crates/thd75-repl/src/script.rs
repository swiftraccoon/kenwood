//! The commands of `--script`: one in each line of a UTF-8 text.
//!
//! Empty lines and lines that start with `#` are left out, and white space
//! around a command. The commands are the same as at the prompt; `quit` ends
//! the script.

use std::io::BufRead;
use std::path::Path;

/// The commands of a script, in their order.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Script {
    commands: Vec<String>,
}

impl Script {
    /// The commands.
    #[must_use]
    pub(crate) fn commands(&self) -> &[String] {
        &self.commands
    }

    /// The commands, for the caller to keep.
    #[must_use]
    pub(crate) fn into_commands(self) -> Vec<String> {
        self.commands
    }

    /// Read a script to its end.
    ///
    /// # Errors
    ///
    /// The error of the reader, also when the text is not UTF-8.
    pub(crate) fn from_reader<R: BufRead>(reader: R) -> std::io::Result<Self> {
        let mut commands = Vec::new();
        for line in reader.lines() {
            let line = line?;
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            commands.push(trimmed.to_string());
        }
        Ok(Self { commands })
    }

    /// Read the script at `path`, or from standard input for `-`.
    ///
    /// # Errors
    ///
    /// The file cannot be opened or read.
    pub(crate) fn from_path(path: &Path) -> std::io::Result<Self> {
        if path.as_os_str() == "-" {
            let stdin = std::io::stdin();
            let reader = stdin.lock();
            Self::from_reader(reader)
        } else {
            let file = std::fs::File::open(path)?;
            Self::from_reader(std::io::BufReader::new(file))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn parse(text: &str) -> Result<Script, std::io::Error> {
        Script::from_reader(Cursor::new(text.as_bytes()))
    }

    #[test]
    fn skips_comments() -> TestResult {
        let s = parse("# first\nid\n# second\nbattery\n")?;
        assert_eq!(s.commands, vec!["id".to_string(), "battery".to_string()]);
        Ok(())
    }

    #[test]
    fn skips_blank_lines() -> TestResult {
        let s = parse("id\n\n\nbattery\n")?;
        assert_eq!(s.commands, vec!["id".to_string(), "battery".to_string()]);
        Ok(())
    }

    #[test]
    fn trims_whitespace() -> TestResult {
        let s = parse("  id  \n\tbattery\n")?;
        assert_eq!(s.commands, vec!["id".to_string(), "battery".to_string()]);
        Ok(())
    }

    #[test]
    fn preserves_order() -> TestResult {
        let s = parse("one\ntwo\nthree\n")?;
        assert_eq!(s.commands, vec!["one", "two", "three"]);
        Ok(())
    }

    #[test]
    fn empty_file_is_valid() -> TestResult {
        let s = parse("")?;
        assert_eq!(s.commands, Vec::<String>::new());
        Ok(())
    }

    #[test]
    fn only_comments_is_valid() -> TestResult {
        let s = parse("# foo\n# bar\n\n")?;
        assert_eq!(s.commands, Vec::<String>::new());
        Ok(())
    }
}
