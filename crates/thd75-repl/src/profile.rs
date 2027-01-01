//! The command `profile`: settings of the radio that are kept in a file.
//!
//! A command that replaces a file, writes to the radio or ends a change holds
//! only for what the command just before it showed.

use std::path::{Path, PathBuf};

use cli_console::aprintln;
use kenwood_thd75::memory::profiles::{
    OperatingProfile, ProfileChange, ProfileError, ProfileField, ProfilePlan, ProfileRollback,
    ProfileSlot, ProfileStore, ProfileValue,
};
use kenwood_thd75::recovery::RecoveryOutcome;
use kenwood_thd75::{MemoryImage, Radio, WritableMcpPage};
use kenwood_transport::Transport;

use crate::command::CommandResult;
use crate::signals::SignalRouter;
use crate::{AppResult, output};

#[cfg(test)]
mod tests;

/// The last line of a comparison.
const NO_CHANGE_TO_APPLY: &str = "There is no change to apply.";

#[derive(Default)]
pub(super) struct Editor {
    review: Option<Review>,
    /// The directory of a scripted radio, in place of that of the user.
    isolated: Option<PathBuf>,
}

/// Whether the words after `profile` make sense as the only command of a
/// connection. The others need what an earlier one has shown.
///
/// # Errors
///
/// A word is wrong.
pub(super) fn works_alone(words: &[&str]) -> AppResult<bool> {
    match words {
        ["save", name, fields @ ..] => {
            let _slot: ProfileSlot = name.parse()?;
            let _fields = selection(fields)?;
        }
        ["preview" | "diff", name] => {
            let _slot: ProfileSlot = name.parse()?;
        }
        ["replace", _, ..] | ["apply", _] | ["rollback" | "accept" | "discard"] => {
            return Ok(false);
        }
        _ => {
            let _command = Command::parse(words)?;
        }
    }
    Ok(true)
}

/// What the last command showed.
enum Review {
    File(OperatingProfile),
    Live(OperatingProfile, ProfilePlan),
    Journal(ProfileRollback),
}

impl Editor {
    #[cfg(any(test, feature = "testing"))]
    pub(super) fn simulated() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        Self {
            review: None,
            isolated: Some(std::env::temp_dir().join(format!(
                "thd75-repl-profiles-{}-{}",
                std::process::id(),
                SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ))),
        }
    }

    fn store(&self) -> Result<ProfileStore, ProfileError> {
        self.isolated
            .as_ref()
            .map_or_else(ProfileStore::for_user, |path| Ok(ProfileStore::new(path)))
    }

    /// Run `profile` with these words after it. A signal waits for its end.
    pub(super) async fn run(
        &mut self,
        radio: &mut Radio<impl Transport>,
        args: &[&str],
        signals: &SignalRouter,
    ) -> CommandResult {
        cli_console::check()?;
        let guard = signals.begin_critical()?;
        let result = self.execute(radio, args).await;
        guard.finish_programming(radio, result.map_err(Into::into))
    }

    async fn execute(&mut self, radio: &mut Radio<impl Transport>, args: &[&str]) -> AppResult<()> {
        // Every command forgets what the last one showed, also one that fails.
        let prior = self.review.take();
        let store = self.store()?;
        self.review = match args {
            ["save", name, fields @ ..] => {
                let slot = name.parse()?;
                let fields = selection(fields)?;
                require_empty(&store, slot)?;
                let profile = OperatingProfile::capture_live(slot, radio, &fields).await?;
                save(&store, &profile)?;
                None
            }
            ["replace", name, source @ ..] => {
                let slot = name.parse()?;
                let original = match prior {
                    Some(Review::File(profile)) if profile.slot() == slot => profile,
                    _ => return Err(format!("Use profile inspect {slot} first.").into()),
                };
                if store.load(slot)? != original {
                    return Err(ProfileError::SlotChanged.into());
                }
                let replacement = match source {
                    ["from", file, fields @ ..] => {
                        capture(slot, Path::new(file), &selection(fields)?)?
                    }
                    fields => {
                        OperatingProfile::capture_live(slot, radio, &selection(fields)?).await?
                    }
                };
                store.replace_if(&original, &replacement)?;
                aprintln!("Replaced {slot} on disk.");
                inspect(&replacement);
                None
            }
            [action @ ("preview" | "diff"), name] => {
                let profile = store.load(name.parse()?)?;
                let preview = *action == "preview";
                if preview && store.pending()?.is_some() {
                    return Err("Review the pending change with profile journal first.".into());
                }
                let plan = profile.preview(radio).await?;
                display(&plan);
                if preview && !plan.is_empty() {
                    aprintln!("profile apply {} writes this.", profile.slot());
                    Some(Review::Live(profile, plan))
                } else {
                    aprintln!("{NO_CHANGE_TO_APPLY}");
                    None
                }
            }
            ["apply", name] => {
                apply(radio, &store, prior, name.parse()?).await?;
                None
            }
            [action @ ("rollback" | "accept")] => {
                let Some(Review::Journal(pending)) = prior else {
                    return Err("Review the pending change with profile journal first.".into());
                };
                if *action == "accept" {
                    store.accept(&pending)?;
                    aprintln!("{}", output::CHANGE_KEPT);
                } else {
                    match store.rollback(radio, &pending).await? {
                        RecoveryOutcome::Restored => aprintln!("{}", output::CHANGE_UNDONE),
                        RecoveryOutcome::Unchanged => aprintln!("{}", output::NOTHING_TO_UNDO),
                    }
                }
                None
            }
            ["discard"] => {
                aprintln!("The preview is forgotten. The saved profiles stay.");
                None
            }
            _ => Command::parse(args)?.run(&store)?,
        };
        Ok(())
    }
}

async fn apply(
    radio: &mut Radio<impl Transport>,
    store: &ProfileStore,
    prior: Option<Review>,
    slot: ProfileSlot,
) -> AppResult<()> {
    let Some(Review::Live(profile, plan)) = prior else {
        return Err(format!("Use profile preview {slot} first.").into());
    };
    if profile.slot() != slot || store.load(slot)? != profile {
        return Err(
            format!("This is not what the preview showed. Use profile preview {slot}.").into(),
        );
    }
    let pages = match plan.apply_journaled(radio, store).await {
        Ok(pages) => pages,
        // Nothing was written, so there is no journal to look at.
        Err(error) if matches!(store.pending(), Ok(None)) => return Err(error.into()),
        Err(error) => {
            return Err(
                format!("{error}. Use profile journal to review the pending change.").into(),
            );
        }
    };
    aprintln!(
        "Applied {slot}. Memory pages written and read back: {}.",
        pages.len()
    );
    aprintln!("Next is profile journal, then profile rollback or profile accept.");
    Ok(())
}

/// A command that needs no radio, with its values. Its file is named, but not
/// opened yet.
#[derive(Debug)]
pub(super) enum Command<'a> {
    Fields,
    List,
    Journal,
    Inspect(ProfileSlot),
    Compare(ProfileSlot, ProfileSlot),
    Diff(ProfileSlot, &'a Path),
    Import(ProfileSlot, &'a Path, Vec<ProfileField>),
}

impl<'a> Command<'a> {
    /// Read the words after `profile`.
    pub(super) fn parse(words: &[&'a str]) -> AppResult<Self> {
        Ok(match words {
            ["fields"] => Self::Fields,
            ["list"] => Self::List,
            ["journal"] => Self::Journal,
            ["inspect", name] => Self::Inspect(name.parse()?),
            ["compare", left, right] => Self::Compare(left.parse()?, right.parse()?),
            ["diff", name, file] => Self::Diff(name.parse()?, Path::new(*file)),
            ["import", name, file, fields @ ..] => {
                Self::Import(name.parse()?, Path::new(*file), selection(fields)?)
            }
            _ => {
                return Err(
                    "Invalid profile command. See help profile or thd75-repl profile --help."
                        .into(),
                );
            }
        })
    }

    /// Run it with the profiles of the user.
    pub(super) fn run_offline(&self) -> AppResult<()> {
        let _review = self.run(&ProfileStore::for_user()?)?;
        Ok(())
    }

    fn run(&self, store: &ProfileStore) -> AppResult<Option<Review>> {
        match self {
            Self::Fields => {
                for field in ProfileField::ALL {
                    aprintln!("{field}: {}", field.label());
                }
                aprintln!("Supported settings: {}.", ProfileField::ALL.len());
            }
            Self::List => {
                let mut count = 0;
                for slot in ProfileSlot::ALL {
                    match store.load(slot) {
                        Ok(profile) => {
                            aprintln!("{slot} settings: {}.", profile.values().len());
                            count += 1;
                        }
                        Err(ProfileError::Missing(_)) => aprintln!("{slot}: empty."),
                        Err(error) => return Err(error.into()),
                    }
                }
                aprintln!("Saved profiles: {count}.");
            }
            Self::Journal => {
                if let Some(pending) = store.pending()? {
                    journal(&pending);
                    return Ok(Some(Review::Journal(pending)));
                }
                aprintln!("No pending profile change.");
            }
            Self::Inspect(slot) => {
                let profile = store.load(*slot)?;
                inspect(&profile);
                return Ok(Some(Review::File(profile)));
            }
            Self::Compare(left, right) => compare(&store.load(*left)?, &store.load(*right)?),
            Self::Diff(slot, file) => {
                let profile = store.load(*slot)?;
                display(&profile.plan(&MemoryImage::open(file)?)?);
                aprintln!("{NO_CHANGE_TO_APPLY}");
            }
            Self::Import(slot, file, fields) => {
                require_empty(store, *slot)?;
                save(store, &capture(*slot, file, fields)?)?;
            }
        }
        Ok(None)
    }
}

fn selection(fields: &[&str]) -> AppResult<Vec<ProfileField>> {
    if fields.is_empty() {
        return Ok(ProfileField::ALL.to_vec());
    }
    let mut selected = Vec::new();
    for name in fields {
        let field = name.parse()?;
        if selected.contains(&field) {
            return Err(format!("Duplicate setting {field}. Select it only once.").into());
        }
        selected.push(field);
    }
    Ok(selected)
}

fn capture(slot: ProfileSlot, file: &Path, fields: &[ProfileField]) -> AppResult<OperatingProfile> {
    let image = MemoryImage::open(file)?;
    Ok(OperatingProfile::capture(slot, &image, fields)?)
}

fn require_empty(store: &ProfileStore, slot: ProfileSlot) -> AppResult<()> {
    match store.load(slot) {
        Err(ProfileError::Missing(_)) => Ok(()),
        Ok(_) => Err(format!(
            "{slot} is saved already. Use profile inspect {slot}, then profile replace {slot}."
        )
        .into()),
        Err(error) => Err(error.into()),
    }
}

fn save(store: &ProfileStore, profile: &OperatingProfile) -> AppResult<()> {
    store.save(profile)?;
    aprintln!(
        "Saved {} to {}",
        profile.slot(),
        store.path(profile.slot()).display()
    );
    inspect(profile);
    Ok(())
}

fn inspect(profile: &OperatingProfile) {
    aprintln!("Profile: {}.", profile.slot());
    for (field, value) in profile.values() {
        aprintln!("{} ({field}): {value}.", field.label());
    }
    aprintln!("Saved settings: {}.", profile.values().len());
}

fn compare(left: &OperatingProfile, right: &OperatingProfile) {
    aprintln!("Comparing {} to {}.", left.slot(), right.slot());
    let mut count = 0;
    for field in ProfileField::ALL {
        let lookup = |profile: &OperatingProfile| {
            profile
                .values()
                .find_map(|(key, value)| (field == key).then_some(value))
        };
        let display = |stored: Option<ProfileValue>| {
            stored.map_or_else(|| "omitted".to_owned(), |value| value.to_string())
        };
        let (first, second) = (lookup(left), lookup(right));
        if first != second {
            aprintln!(
                "{}: {} to {}.",
                field.label(),
                display(first),
                display(second)
            );
            count += 1;
        }
    }
    aprintln!("Differences: {count}.");
}

fn display(plan: &ProfilePlan) {
    if let Some(identity) = plan.identity() {
        aprintln!("{}", output::radio_identity(identity));
    }
    aprintln!("Changes to match {}.", plan.slot());
    changes(plan.changes(), plan.pages());
}

fn changes(changes: &[ProfileChange], pages: &[WritableMcpPage]) {
    for change in changes {
        aprintln!(
            "{}: {} to {}.",
            change.field.label(),
            change.before,
            change.after
        );
    }
    aprintln!("Changed settings: {}.", changes.len());
    if !pages.is_empty() {
        aprintln!("{}", output::memory_pages(pages.iter().copied()));
    }
}

fn journal(pending: &ProfileRollback) {
    aprintln!("Profile: {}", pending.slot());
    aprintln!("{}", output::radio_identity(pending.identity()));
    changes(pending.changes(), pending.pages());
    if pending.ready() {
        aprintln!("profile rollback undoes the change, profile accept keeps it.");
    } else {
        aprintln!("The change ended before its first write.");
        aprintln!("Check the radio, then enter profile accept.");
    }
}
