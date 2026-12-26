//! Changing many memory channels.

use super::{Progress, Radio};
use crate::error::Error;
use crate::types::{CatMemoryChannelRecord, MemoryChannelAddress};
use kenwood_transport::Transport;

/// What to do with a memory channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelWrite {
    /// Store this in it.
    Store(CatMemoryChannelRecord),
    /// Erase it.
    Clear,
}

/// The channels that were changed, in order. Each stored one has its record as
/// the radio keeps it, and each erased one `None`.
pub type ProgrammedChannels = Vec<(MemoryChannelAddress, Option<CatMemoryChannelRecord>)>;

/// A channel that could not be changed. The ones after it were not tried.
#[derive(Debug, thiserror::Error)]
#[error("memory channel {failed}: {source}")]
pub struct ChannelBatchError {
    /// The channels that were changed before.
    pub completed: ProgrammedChannels,
    /// The channel that failed. It may have been changed.
    pub failed: MemoryChannelAddress,
    /// Why.
    pub source: Box<Error>,
}

impl<T: Transport> Radio<T> {
    /// Store or erase many memory channels, one after another.
    ///
    /// ```rust,no_run
    /// use kenwood_tmd750::Radio;
    /// use kenwood_tmd750::radio::ChannelWrite;
    /// use kenwood_tmd750::types::{Frequency, MemoryChannelAddress, SelectableMode, Tuning};
    /// use kenwood_transport::Transport;
    ///
    /// async fn fill<T: Transport>(
    ///     radio: &mut Radio<T>,
    /// ) -> Result<(), Box<dyn std::error::Error>> {
    ///     let simplex = Tuning::new(Frequency::from_mhz_str("146.520")?, SelectableMode::Fm);
    ///     let writes = [
    ///         (MemoryChannelAddress::regular(40)?, ChannelWrite::Store(simplex.into())),
    ///         (MemoryChannelAddress::regular(41)?, ChannelWrite::Clear),
    ///     ];
    ///     let done = radio.program_memory_channels(&writes, |_| {}).await?;
    ///     println!("{} channels changed", done.len());
    ///     Ok(())
    /// }
    /// ```
    ///
    /// This is [`Self::write_memory_channel`] and [`Self::clear_memory_channel`]
    /// for each of them, in normal operation. `progress` is called after each
    /// channel. Names are given in programming mode, in which
    /// [`Channels`](crate::memory::Channels) also writes many channels at once.
    ///
    /// # Errors
    ///
    /// Returns a [`ChannelBatchError`] at the first channel that fails.
    pub async fn program_memory_channels(
        &mut self,
        writes: &[(MemoryChannelAddress, ChannelWrite)],
        mut progress: impl FnMut(Progress),
    ) -> Result<ProgrammedChannels, ChannelBatchError> {
        let mut completed = Vec::with_capacity(writes.len());
        for (address, write) in writes {
            let result = match write {
                ChannelWrite::Store(record) => self
                    .write_memory_channel(*address, record.clone())
                    .await
                    .map(Some),
                ChannelWrite::Clear => self.clear_memory_channel(*address).await.map(|()| None),
            };
            match result {
                Ok(stored) => completed.push((*address, stored)),
                Err(source) => {
                    return Err(ChannelBatchError {
                        completed,
                        failed: *address,
                        source: Box::new(source),
                    });
                }
            }
            progress(Progress {
                done: completed.len(),
                total: writes.len(),
            });
        }
        Ok(completed)
    }
}
