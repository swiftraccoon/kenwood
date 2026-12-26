//! The arguments of a command line.

use crate::Error;
use crate::value::invalid;

/// The words of a command line. The first one can be the path of the program
/// or its name; the result does not have it.
pub(crate) fn arguments<'a>(line: &'a str, program: &str) -> Vec<&'a str> {
    let mut words = line.split_whitespace().peekable();
    let name = program.rsplit('/').next();
    let _program = words.next_if(|word| *word == program || Some(*word) == name);
    words.collect()
}

/// The arguments of a command that takes `N` of them.
pub(crate) fn exactly<'a, const N: usize>(
    command: &'static str,
    arguments: &[&'a str],
) -> Result<[&'a str; N], Error> {
    arguments.try_into().map_err(|_error| Error::ArgumentCount {
        command,
        expected: N,
        actual: arguments.len(),
    })
}

/// The arguments of a command line as `getopts` splits them.
pub(crate) struct Options<'a> {
    /// The options with their values; the value of an option that takes none is
    /// empty.
    pub(crate) options: Vec<(char, &'a str)>,
    /// The other arguments.
    pub(crate) others: Vec<&'a str>,
}

impl<'a> Options<'a> {
    /// Splits arguments. `known` has the letter of every option of the program,
    /// with a `:` after it when the option takes a value.
    pub(crate) fn split(arguments: &[&'a str], known: &str) -> Result<Self, Error> {
        let mut options = Vec::new();
        let mut others = Vec::new();
        let mut arguments = arguments.iter().copied();
        while let Some(argument) = arguments.next() {
            if argument == "--" {
                others.extend(arguments);
                break;
            }
            let letters = argument.strip_prefix('-').unwrap_or_default();
            if letters.is_empty() {
                others.push(argument);
                continue;
            }
            let mut letters = letters.chars();
            while let Some(letter) = letters.next() {
                let Some((_, after)) = known.split_once(letter).filter(|_| letter != ':') else {
                    return Err(invalid("option", argument, "one that the program has"));
                };
                if !after.starts_with(':') {
                    options.push((letter, ""));
                    continue;
                }
                let attached = Some(letters.as_str()).filter(|value| !value.is_empty());
                let value = attached
                    .or_else(|| arguments.next())
                    .ok_or_else(|| invalid("option", argument, "followed by a value"))?;
                options.push((letter, value));
                break;
            }
        }
        Ok(Self { options, others })
    }

    /// The value of an option; of the same option twice the last one counts.
    pub(crate) fn find(&self, letter: char) -> Option<&'a str> {
        let mut options = self.options.iter();
        let option = options.rfind(|(option, _value)| *option == letter);
        option.map(|(_option, value)| *value)
    }
}
