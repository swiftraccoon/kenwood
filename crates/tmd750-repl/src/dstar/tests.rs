//! Tests of `dstar start` and `dstar probe` without a radio and a reflector.

use std::fmt;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use dstar_station::{DstarStation, LinkState, NotLinked, StationConfig};
use tokio::sync::mpsc::unbounded_channel;
use tokio::time::timeout;

use super::session::{attend, outcome};
use super::typed::LinkChange;

mod run;

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

#[tokio::test(start_paused = true)]
async fn a_typed_change_is_answered_and_the_run_goes_on() -> TestResult {
    let station = DstarStation::new(StationConfig::new("N0CALL".parse()?));
    let (typed, changes) = unbounded_channel();
    typed.send(LinkChange::To("XRF012A".parse()?))?;
    typed.send(LinkChange::End)?;
    drop(typed);

    let lines = Mutex::new(Vec::new());
    let tell = |line: &dyn fmt::Display| {
        let mut lines = lines.lock().unwrap_or_else(PoisonError::into_inner);
        lines.push(line.to_string());
    };
    let ended = timeout(Duration::from_secs(60), attend(&station, changes, &tell)).await;
    assert!(ended.is_err(), "{ended:?}");
    assert_eq!(
        lines.into_inner()?,
        [
            "Linking to XRF012A.",
            "The address of XRF012A is not known. To link to it, type its address, too, such as \
             link XRF012A 192.0.2.7.",
            "No reflector is linked.",
        ]
    );
    Ok(())
}

#[test]
fn each_outcome_of_a_change_is_a_sentence() -> TestResult {
    for (outcome_of, sentence) in [
        (
            Ok(LinkState::Linked("REF030C".parse()?)),
            "Linked to REF030C.",
        ),
        (Ok(LinkState::NotLinked), "No reflector is linked."),
        (
            Err(NotLinked::NoneNamed),
            "No reflector was linked from this computer yet. To link to one, type its name, such \
             as link REF030C.",
        ),
        (
            Err(NotLinked::Ended),
            "the station has ended with its runtime.",
        ),
    ] {
        assert_eq!(outcome(outcome_of), sentence);
    }
    Ok(())
}
