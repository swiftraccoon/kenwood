//! Values in binary data.
//!
//! Numbers are little-endian. A list has the number of its items before them,
//! in eight bytes; a text is the list of its UTF-8 bytes.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::Error;
use crate::value::invalid;

/// The version of the formats that [`encode`] writes.
const VERSION: u8 = 1;

/// A value with a binary form.
pub(crate) trait Binary: Sized {
    /// Appends the value to the data.
    fn write(&self, data: &mut Vec<u8>);

    /// Takes the value from the start of the data.
    fn read(data: &mut &[u8]) -> Result<Self, Error>;
}

/// Writes the name of a format, its version and a value.
pub(crate) fn encode(format: &str, value: &impl Binary) -> Vec<u8> {
    let mut data = format.as_bytes().to_vec();
    VERSION.write(&mut data);
    value.write(&mut data);
    data
}

/// Reads what [`encode`] writes.
pub(crate) fn decode<T: Binary>(format: &'static str, data: &[u8]) -> Result<T, Error> {
    let mut data = data
        .strip_prefix(format.as_bytes())
        .ok_or(Error::WrongFormat { format })?;
    match u8::read(&mut data)? {
        VERSION => read_all(data),
        version => Err(invalid("version", &version.to_string(), "1")),
    }
}

/// Reads a value that is all of the data.
pub(crate) fn read_all<T: Binary>(mut data: &[u8]) -> Result<T, Error> {
    let value = T::read(&mut data)?;
    match data.len() {
        0 => Ok(value),
        count => Err(Error::TrailingBytes { count }),
    }
}

/// Appends the position of a value in the list of all possible ones.
pub(crate) fn write_choice<T: PartialEq>(value: &T, choices: &[T], data: &mut Vec<u8>) {
    let position = choices.iter().take_while(|choice| *choice != value).count();
    u8::try_from(position).unwrap_or(u8::MAX).write(data);
}

/// Takes the position of a value in the list of all possible ones.
pub(crate) fn read_choice<T: Copy>(
    field: &'static str,
    choices: &[T],
    data: &mut &[u8],
) -> Result<T, Error> {
    let position = u8::read(data)?;
    choices
        .get(usize::from(position))
        .copied()
        .ok_or_else(|| Error::OutOfRange {
            field,
            value: position.into(),
            minimum: 0,
            maximum: i64::try_from(choices.len()).unwrap_or(i64::MAX) - 1,
        })
}

/// Takes a number of bytes from the start of the data.
pub(crate) fn take<const COUNT: usize>(data: &mut &[u8]) -> Result<[u8; COUNT], Error> {
    let (bytes, rest) = data.split_first_chunk().ok_or(Error::Truncated)?;
    *data = rest;
    Ok(*bytes)
}

impl Binary for u8 {
    fn write(&self, data: &mut Vec<u8>) {
        data.push(*self);
    }

    fn read(data: &mut &[u8]) -> Result<Self, Error> {
        take(data).map(Self::from_le_bytes)
    }
}

impl Binary for u32 {
    fn write(&self, data: &mut Vec<u8>) {
        data.extend(self.to_le_bytes());
    }

    fn read(data: &mut &[u8]) -> Result<Self, Error> {
        take(data).map(Self::from_le_bytes)
    }
}

impl<T: Binary> Binary for Vec<T> {
    fn write(&self, data: &mut Vec<u8>) {
        write_count(self.len(), data);
        for item in self {
            item.write(data);
        }
    }

    fn read(data: &mut &[u8]) -> Result<Self, Error> {
        let count = take(data).map(u64::from_le_bytes)?;
        (0..count).map(|_position| T::read(data)).collect()
    }
}

impl Binary for String {
    fn write(&self, data: &mut Vec<u8>) {
        write_count(self.len(), data);
        data.extend(self.as_bytes());
    }

    fn read(data: &mut &[u8]) -> Result<Self, Error> {
        Self::from_utf8(Vec::read(data)?)
            .map_err(|_error| Error::InvalidEncoding { encoding: "UTF-8" })
    }
}

/// Reading fails when a key occurs twice.
impl<K: Binary + Ord + fmt::Display, V: Binary> Binary for BTreeMap<K, V> {
    fn write(&self, data: &mut Vec<u8>) {
        write_count(self.len(), data);
        for (key, value) in self {
            key.write(data);
            value.write(data);
        }
    }

    fn read(data: &mut &[u8]) -> Result<Self, Error> {
        let count = take(data).map(u64::from_le_bytes)?;
        let mut map = Self::new();
        for _position in 0..count {
            let (key, value) = (K::read(data)?, V::read(data)?);
            if map.contains_key(&key) {
                let name = key.to_string();
                return Err(Error::Duplicate { name });
            }
            let _none = map.insert(key, value);
        }
        Ok(map)
    }
}

/// Reading fails when an item occurs twice.
impl<K: Binary + Ord + fmt::Display> Binary for BTreeSet<K> {
    fn write(&self, data: &mut Vec<u8>) {
        write_count(self.len(), data);
        for key in self {
            key.write(data);
        }
    }

    fn read(data: &mut &[u8]) -> Result<Self, Error> {
        BTreeMap::<K, ()>::read(data).map(|map| map.into_keys().collect())
    }
}

/// Nothing, the value of an item in a set.
impl Binary for () {
    fn write(&self, _data: &mut Vec<u8>) {}

    fn read(_data: &mut &[u8]) -> Result<Self, Error> {
        Ok(())
    }
}

fn write_count(count: usize, data: &mut Vec<u8>) {
    data.extend(u64::try_from(count).unwrap_or(u64::MAX).to_le_bytes());
}
