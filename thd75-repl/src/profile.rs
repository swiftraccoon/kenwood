//! Operating profiles. Only the immediately preceding profile review can
//! authorize replacing a file, applying a live preview or resolving a journal.

use std::path::{Path, PathBuf};

use kenwood_thd75::memory::profiles::{
    OperatingProfile, ProfileChange, ProfileError, ProfileField, ProfilePlan, ProfileRollback,
    ProfileSlot, ProfileStore, ProfileValue,
};
use kenwood_thd75::recovery::RecoveryOutcome;
use kenwood_thd75::{Radio, WritableMcpPage};
use kenwood_transport::Transport;
use thd75_repl::aprintln;

use crate::{AppResult, ProcessSignalRouter, backup, finish_output};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Editor {
    review: Option<Review>,
    isolated: Option<PathBuf>,
}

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

    pub(super) async fn run(
        &mut self,
        radio: &mut Radio<impl Transport>,
        args: &[&str],
        signals: &ProcessSignalRouter,
    ) -> AppResult<()> {
        finish_output(Ok(()))?;
        let guard = signals.begin_critical()?;
        let result = self.execute(radio, args).await;
        guard.finish_programming(radio, result)
    }

    async fn execute(&mut self, radio: &mut Radio<impl Transport>, args: &[&str]) -> AppResult<()> {
        // Invalid arguments, failed reads and write attempts consume prior reviews.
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
                    _ => return Err("Use profile inspect on this slot before replacing it.".into()),
                };
                if store.load(slot)? != original {
                    return Err(ProfileError::SlotChanged.into());
                }
                let replacement = match source {
                    ["from", file, fields @ ..] => capture(slot, file, fields)?,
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
                    aprintln!(
                        "Use profile apply {} to write or profile discard to cancel.",
                        profile.slot()
                    );
                    Some(Review::Live(profile, plan))
                } else {
                    aprintln!("No profile write staged.");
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
                    aprintln!("Current settings kept. Profile journal removed.");
                } else {
                    match store.rollback(radio, &pending).await? {
                        RecoveryOutcome::Restored => {
                            aprintln!("Original profile settings restored and verified.");
                        }
                        RecoveryOutcome::Unchanged => {
                            aprintln!("Original settings verified. No changes needed.");
                        }
                    }
                }
                None
            }
            ["discard"] => {
                aprintln!("Profile review cleared. Saved files unchanged.");
                None
            }
            _ => local(&store, args)?,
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
        return Err("Use profile preview on this slot before applying it.".into());
    };
    if profile.slot() != slot || store.load(slot)? != profile {
        return Err("The profile differs from the preview. Preview this slot again.".into());
    }
    let pages = plan.apply_journaled(radio, store).await.inspect_err(|_| {
        aprintln!("Check profile journal before another change.");
    })?;
    aprintln!("Applied {slot}. Verified pages: {}.", pages.len());
    aprintln!("Use profile journal before profile rollback or profile accept.");
    Ok(())
}

pub(super) fn offline(args: &[&str]) -> AppResult<()> {
    let _review = local(&ProfileStore::for_user()?, args)?;
    Ok(())
}

fn local(store: &ProfileStore, args: &[&str]) -> AppResult<Option<Review>> {
    match args {
        ["fields"] => {
            for field in ProfileField::ALL {
                aprintln!("{field}: {}", field.label());
            }
            aprintln!("Supported settings: {}.", ProfileField::ALL.len());
        }
        ["list"] => {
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
        ["import", name, path, fields @ ..] => {
            let slot = name.parse()?;
            require_empty(store, slot)?;
            save(store, &capture(slot, path, fields)?)?;
        }
        ["inspect", name] => {
            let profile = store.load(name.parse()?)?;
            inspect(&profile);
            return Ok(Some(Review::File(profile)));
        }
        ["diff", name, path] => {
            let profile = store.load(name.parse()?)?;
            display(&profile.plan(&backup::load(Path::new(path))?)?);
            aprintln!("Backup comparison only. No profile write staged.");
        }
        ["compare", left, right] => {
            compare(&store.load(left.parse()?)?, &store.load(right.parse()?)?);
        }
        ["journal"] => {
            if let Some(pending) = store.pending()? {
                journal(&pending);
                return Ok(Some(Review::Journal(pending)));
            }
            aprintln!("No pending profile change.");
        }
        _ => {
            return Err(
                "Invalid profile command. See help profile or thd75-repl profile --help.".into(),
            );
        }
    }
    Ok(None)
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

fn capture(slot: ProfileSlot, file: &str, fields: &[&str]) -> AppResult<OperatingProfile> {
    let fields = selection(fields)?;
    Ok(OperatingProfile::capture(
        slot,
        &backup::load(Path::new(file))?,
        &fields,
    )?)
}

fn require_empty(store: &ProfileStore, slot: ProfileSlot) -> AppResult<()> {
    match store.load(slot) {
        Err(ProfileError::Missing(_)) => Ok(()),
        Ok(_) => Err(format!("Use profile inspect {slot} then profile replace {slot}.").into()),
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
        aprintln!(
            "Radio {} model {}.",
            identity.serial_number(),
            identity.model_code()
        );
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
        let numbers = pages
            .iter()
            .map(|page| format!("{:04X}", page.as_raw()))
            .collect::<Vec<_>>()
            .join(" ");
        aprintln!("Guarded pages: {numbers}.");
    }
}

fn journal(pending: &ProfileRollback) {
    let identity = pending.identity();
    aprintln!(
        "Pending {} change on radio {} model {}.",
        pending.slot(),
        identity.serial_number(),
        identity.model_code()
    );
    changes(pending.changes(), pending.pages());
    if pending.ready() {
        aprintln!("Use profile rollback to restore or profile accept to keep current settings.");
    } else {
        aprintln!("Comparison incomplete. Check a backup before profile accept.");
    }
}
