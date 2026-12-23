# checked-newtype

Macros that implement the standard formatting and conversion traits of checked
newtypes. The crate has no dependencies and works in `no_std` crates; the macro
for a stored `String` needs an allocator.

A checked newtype stores a number or a text and accepts only valid values. You
write the type, its constructor `new` and its accessor. One line adds the
traits:

```rust
use checked_newtype::{checked_integer_traits, forward_formats};

/// A channel number from 0 to 999.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Channel(u16);

/// A number above 999.
#[derive(Debug, PartialEq)]
pub struct ChannelError(u16);

impl Channel {
    pub const fn new(number: u16) -> Result<Self, ChannelError> {
        if number <= 999 {
            Ok(Self(number))
        } else {
            Err(ChannelError(number))
        }
    }

    pub const fn number(self) -> u16 {
        self.0
    }
}

checked_integer_traits!(Channel, u16, number, ChannelError);
forward_formats!(Channel, number: Display);

let channel = Channel::try_from(42)?;
assert_eq!(u16::from(channel), 42);
assert_eq!(format!("{channel:03} {channel:#x}"), "042 0x2a");
assert_eq!(Channel::try_from(1000), Err(ChannelError(1000)));
# Ok::<(), ChannelError>(())
```

| Macro | The type stores | Traits |
| --- | --- | --- |
| `checked_value_traits!` | any value that `new` checks | `TryFrom` and `From` for the value |
| `checked_integer_traits!` | an integer that `new` checks | the two above, `Binary`, `Octal`, `LowerHex`, `UpperHex` |
| `full_range_integer_traits!` | an integer without invalid values | `From` in both directions, `Binary`, `Octal`, `LowerHex`, `UpperHex` |
| `finite_float_traits!` | a float that is never NaN | `Eq`, `Ord`, `PartialOrd`, `Hash` |
| `checked_text_traits!` | a text that `new` checks, in any form | `AsRef<str>`, `Display`, `FromStr`, `TryFrom<&str>` |
| `checked_string_traits!` | the same as a `String` | the four above, `TryFrom<String>`, `From` into `String` |
| `forward_formats!` | anything with an accessor | the `core::fmt` traits that the call names |

The documentation of each macro names the methods that the type must have. A
missing one is a compile error at the call.

GPL-2.0-or-later.
