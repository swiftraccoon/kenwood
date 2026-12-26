//! The session of a step that failed.

use std::fmt;

use super::error::StateError;

/// A step of a session from one state to the next failed.
#[derive(Debug)]
pub struct Failed<S> {
    /// The session, unchanged.
    pub session: S,
    /// Why the step failed.
    pub error: StateError,
}

impl<S> fmt::Display for Failed<S> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "the session did not change: {}", self.error)
    }
}

impl<S: fmt::Debug> std::error::Error for Failed<S> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;

    #[test]
    fn a_failed_step_names_its_cause() -> Result<(), Box<dyn Error>> {
        let failed = Failed {
            session: "session",
            error: StateError::DeadlineOverflow,
        };
        assert_eq!(
            failed.to_string(),
            "the session did not change: the passed time is too close to the end of the clock",
            "text of the failed step"
        );
        let cause = failed.source().ok_or("a failed step has a cause")?;
        assert_eq!(
            cause.to_string(),
            StateError::DeadlineOverflow.to_string(),
            "cause of the failed step"
        );
        Ok(())
    }
}
