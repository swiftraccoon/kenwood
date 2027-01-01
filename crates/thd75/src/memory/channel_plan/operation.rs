//! Operations on channels as words, for a command line.

use std::path::PathBuf;

use super::{
    ChannelFieldError, ChannelFields, ChannelPlan, ChannelPlanError, MemoryImage, unescape_word,
};
use crate::error::ValidationError;
use crate::file::OpenError;
use crate::memory::backup::ChannelOrder;
use crate::memory::repeaterbook::{BookError, Correction, CsvLine, RepeaterBook};
use crate::types::{ChannelDisplayName, MemoryGroup, RegularChannel};

/// What words such as `copy 42 43` stand for: something to show, or a change.
///
/// [`parse`](Self::parse) reads the words and opens no file. In names and
/// paths, `%20` stands for a space and `%25` for a percent sign.
///
/// ```rust
/// use kenwood_thd75::memory::channel_plan::ChannelOperation;
/// # use kenwood_thd75::memory::channel_plan::ChannelFields;
/// # use kenwood_thd75::memory::{ChannelEntry, MemoryImage};
/// # use kenwood_thd75::protocol::programming::TOTAL_SIZE;
/// # use kenwood_thd75::types::RegularChannel;
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let mut image = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
/// # for number in RegularChannel::all() {
/// #     image.channels_mut().set(&ChannelEntry::empty(number))?;
/// # }
/// # let fields = ChannelFields::parse(["band=vhf", "hz=145240000", "name=HOME"])?;
/// # fields.create(&image, RegularChannel::new(42)?)?.apply_to_image(&mut image)?;
/// let ChannelOperation::Change(edit) = ChannelOperation::parse(&["copy", "42", "43"])? else {
///     return Err("this changes nothing".into());
/// };
/// edit.plan(&image)?.apply_to_image(&mut image)?;
/// assert_eq!(image.channels().name(RegularChannel::new(43)?)?.as_str(), "HOME");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelOperation {
    /// `show 42`: shows a channel.
    Show(RegularChannel),
    /// `groups`: shows the groups with their names.
    Groups,
    /// `duplicates`: shows channels with the same receive frequency and mode
    /// ([`duplicate_groups`](crate::memory::ChannelAccess::duplicate_groups)).
    Duplicates,
    /// `rows list.csv`: shows the repeaters of a list ([`RepeaterBook::open`]).
    Rows(PathBuf),
    /// `compare list.csv`: shows how the channels differ from a list of repeaters
    /// ([`RepeaterBook::compare`]).
    Compare(PathBuf),
    /// Any other operation changes something.
    Change(ChannelEdit),
}

/// A change of channels or of names of groups, as words ask for it.
///
/// [`ChannelOperation::parse`] reads the words, [`plan`](Self::plan) makes a
/// [`ChannelPlan`] of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelEdit {
    /// `create 42 band=vhf hz=145100000`: adds a channel.
    Create {
        /// Its number, which must be empty.
        channel: RegularChannel,
        /// Its settings.
        fields: ChannelFields,
    },
    /// `edit 42 group=2`, or `bulk 42-46 80 group=2` for several channels: changes
    /// settings.
    Set {
        /// The channels.
        channels: Vec<RegularChannel>,
        /// The new settings.
        fields: ChannelFields,
    },
    /// `copy 42 43`: copies a channel to an empty number.
    Copy {
        /// The channel.
        from: RegularChannel,
        /// The empty number.
        to: RegularChannel,
    },
    /// `move 42 43`, or `reorder 42=43 43=42` for several channels: moves channels
    /// from the first number to the second.
    Move(Vec<(RegularChannel, RegularChannel)>),
    /// `sort name 42-46 80`: puts channels in an order, on the same numbers.
    Sort {
        /// The order.
        order: ChannelOrder,
        /// The channels.
        channels: Vec<RegularChannel>,
    },
    /// `delete 42 44-46`: deletes channels.
    Delete(Vec<RegularChannel>),
    /// `resolve keep 42 remove 43 44`: deletes duplicates of a channel.
    Resolve {
        /// The channel that stays.
        keep: RegularChannel,
        /// Its duplicates.
        remove: Vec<RegularChannel>,
    },
    /// `restore old.d75 42 43`: takes channels from a backup.
    Restore {
        /// The file of the backup.
        backup: PathBuf,
        /// The channels.
        channels: Vec<RegularChannel>,
    },
    /// `group 2=HOME 3=`: names groups. A name can be empty.
    NameGroups(Vec<(MemoryGroup, ChannelDisplayName)>),
    /// `group-restore old.d75 2 3`: takes names of groups from a backup.
    RestoreGroups {
        /// The file of the backup.
        backup: PathBuf,
        /// The groups.
        groups: Vec<MemoryGroup>,
    },
    /// `import list.csv 2=42 3=43`: adds repeaters of a list as channels.
    Import {
        /// The file of the list.
        list: PathBuf,
        /// Lines of the list, each with the empty number for it.
        lines: Vec<(CsvLine, RegularChannel)>,
    },
    /// `correct list.csv 42=input 43=tone 44=both`: takes settings from a list of
    /// repeaters.
    Correct {
        /// The file of the list.
        list: PathBuf,
        /// The channels, each with what is taken from the list.
        corrections: Vec<(RegularChannel, Correction)>,
    },
}

/// Why words are no [`ChannelOperation`].
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ChannelOperationError {
    /// The first word is no operation, or there is no word.
    #[error("there is no channel operation {0:?}")]
    Unknown(String),
    /// Words are missing, or too many, or one lacks its `=`.
    #[error("write this operation like {example:?}")]
    Form {
        /// How the operation is written: one of [`ChannelOperation::EXAMPLES`].
        example: &'static str,
    },
    /// The settings of the channel are not valid.
    #[error(transparent)]
    Fields(#[from] ChannelFieldError),
    /// A number, a name or another word is not valid.
    #[error(transparent)]
    Validation(#[from] ValidationError),
}

/// Why [`ChannelEdit::plan`] makes no plan.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ChannelEditError {
    /// The change is not possible in the image.
    #[error(transparent)]
    Plan(#[from] ChannelPlanError),
    /// The backup cannot be read.
    #[error(transparent)]
    Backup(#[from] OpenError),
    /// The list of repeaters cannot be read, or does not fit the channels.
    #[error(transparent)]
    List(#[from] BookError),
}

impl ChannelOperation {
    /// An example of each operation. Its first word is the name of the operation.
    pub const EXAMPLES: [&str; 19] = [
        "show 42",
        "groups",
        "duplicates",
        "rows list.csv",
        "compare list.csv",
        "create 42 band=vhf hz=145100000 name=HOME",
        "edit 42 shift=minus offset=600000",
        "bulk 42-46 80 group=2 lockout=on",
        "copy 42 43",
        "move 42 43",
        "reorder 42=43 43=42",
        "sort name 42-46 80",
        "delete 42 44-46",
        "resolve keep 42 remove 43 44",
        "restore old.d75 42 43",
        "group 2=City%20Park 3=",
        "group-restore old.d75 2 3",
        "import list.csv 2=42 3=43",
        "correct list.csv 42=input 43=tone 44=both",
    ];

    /// Reads the words of an operation.
    ///
    /// [`ChannelKey`](super::ChannelKey) lists the settings of a channel.
    /// [`RegularChannel::parse_selection`] tells how several channels are written.
    ///
    /// # Errors
    ///
    /// [`ChannelOperationError`] says what is wrong with the words. Whether the
    /// files exist is not checked here.
    pub fn parse(words: &[&str]) -> Result<Self, ChannelOperationError> {
        let edit = match words {
            ["show", channel] => return Ok(Self::Show(channel.parse()?)),
            ["groups"] => return Ok(Self::Groups),
            ["duplicates"] => return Ok(Self::Duplicates),
            ["rows", list] => return Ok(Self::Rows(file(list))),
            ["compare", list] => return Ok(Self::Compare(file(list))),
            ["create", channel, settings @ ..] => ChannelEdit::Create {
                channel: channel.parse()?,
                fields: ChannelFields::parse(settings)?,
            },
            ["edit", channel, settings @ ..] => ChannelEdit::Set {
                channels: vec![channel.parse()?],
                fields: ChannelFields::parse(settings)?,
            },
            ["bulk", values @ ..] => {
                let first_setting = values
                    .iter()
                    .position(|word| word.contains('='))
                    .ok_or_else(|| other_form(words))?;
                let (channels, settings) = values.split_at(first_setting);
                ChannelEdit::Set {
                    channels: RegularChannel::parse_selection(channels)?,
                    fields: ChannelFields::parse(settings)?,
                }
            }
            ["copy", from, to] => ChannelEdit::Copy {
                from: from.parse()?,
                to: to.parse()?,
            },
            ["move", from, to] => ChannelEdit::Move(vec![(from.parse()?, to.parse()?)]),
            ["reorder", moves @ ..] => ChannelEdit::Move(pairs(words, moves, |from, to| {
                Ok((from.parse()?, to.parse()?))
            })?),
            ["sort", order, channels @ ..] => ChannelEdit::Sort {
                order: order.parse()?,
                channels: RegularChannel::parse_selection(channels)?,
            },
            ["delete", channels @ ..] => {
                ChannelEdit::Delete(RegularChannel::parse_selection(channels)?)
            }
            ["resolve", "keep", keep, "remove", channels @ ..] => ChannelEdit::Resolve {
                keep: keep.parse()?,
                remove: RegularChannel::parse_selection(channels)?,
            },
            ["restore", backup, channels @ ..] => ChannelEdit::Restore {
                backup: file(backup),
                channels: RegularChannel::parse_selection(channels)?,
            },
            ["group", names @ ..] => {
                ChannelEdit::NameGroups(pairs(words, names, |group, name| {
                    Ok((
                        group.parse()?,
                        ChannelDisplayName::new(&unescape_word(name))?,
                    ))
                })?)
            }
            ["group-restore", backup, groups @ ..] if !groups.is_empty() => {
                ChannelEdit::RestoreGroups {
                    backup: file(backup),
                    groups: groups
                        .iter()
                        .map(|group| group.parse())
                        .collect::<Result<_, _>>()?,
                }
            }
            ["import", list, lines @ ..] => ChannelEdit::Import {
                list: file(list),
                lines: pairs(words, lines, |line, channel| {
                    Ok((line.parse()?, channel.parse()?))
                })?,
            },
            ["correct", list, corrections @ ..] => ChannelEdit::Correct {
                list: file(list),
                corrections: pairs(words, corrections, |channel, correction| {
                    Ok((channel.parse()?, correction.parse()?))
                })?,
            },
            _ => return Err(other_form(words)),
        };
        Ok(Self::Change(edit))
    }
}

impl ChannelEdit {
    /// Plans the change for `current`. This reads the file that the words name.
    ///
    /// # Errors
    ///
    /// [`ChannelEditError::Backup`] and [`ChannelEditError::List`] if the file
    /// cannot be used, and [`ChannelEditError::Plan`] if the change is not
    /// possible.
    pub fn plan(&self, current: &MemoryImage) -> Result<ChannelPlan, ChannelEditError> {
        Ok(match self {
            Self::Create { channel, fields } => fields.create(current, *channel)?,
            Self::Set { channels, fields } => fields.edit(current, channels)?,
            Self::Copy { from, to } => ChannelPlan::copy(current, *from, *to)?,
            Self::Move(moves) => ChannelPlan::reorder(current, moves)?,
            Self::Sort { order, channels } => ChannelPlan::sort(current, channels, *order)?,
            Self::Delete(channels) => ChannelPlan::delete_many(current, channels)?,
            Self::Resolve { keep, remove } => {
                ChannelPlan::resolve_duplicates(current, *keep, remove)?
            }
            Self::Restore { backup, channels } => {
                ChannelPlan::restore(current, &MemoryImage::open(backup)?, channels)?
            }
            Self::NameGroups(names) => ChannelPlan::rename_groups(current, names)?,
            Self::RestoreGroups { backup, groups } => {
                ChannelPlan::restore_groups(current, &MemoryImage::open(backup)?, groups)?
            }
            Self::Import { list, lines } => RepeaterBook::open(list)?.import(current, lines)?,
            Self::Correct { list, corrections } => {
                RepeaterBook::open(list)?.correct(current, corrections)?
            }
        })
    }
}

/// The error for words that no operation takes.
fn other_form(words: &[&str]) -> ChannelOperationError {
    let name = words.first().copied().unwrap_or_default();
    ChannelOperation::EXAMPLES
        .into_iter()
        .find(|example| example.split(' ').next() == Some(name))
        .map_or_else(
            || ChannelOperationError::Unknown(name.to_owned()),
            |example| ChannelOperationError::Form { example },
        )
}

fn file(word: &str) -> PathBuf {
    unescape_word(word).into()
}

/// Reads values such as `2=42`, which the operation `words` needs.
fn pairs<T>(
    words: &[&str],
    values: &[&str],
    read: impl Fn(&str, &str) -> Result<T, ValidationError>,
) -> Result<Vec<T>, ChannelOperationError> {
    if values.is_empty() {
        return Err(other_form(words));
    }
    values
        .iter()
        .map(|value| {
            let (left, right) = value.split_once('=').ok_or_else(|| other_form(words))?;
            Ok(read(left, right)?)
        })
        .collect()
}
