//! The way back after a test that was interrupted.

use std::path::Path;

use crate::checks::TestResult;
use crate::support::{connected, put_back, turn};

/// Put back all that the radio held before, from the file that
/// `TMD750_PUT_BACK` names. This writes over what was changed since.
#[tokio::test]
#[ignore = "changes a connected TM-D750 when TMD750_PUT_BACK names a file"]
async fn an_interrupted_test_is_undone() -> TestResult {
    let Some(saved) = std::env::var_os("TMD750_PUT_BACK") else {
        println!("nothing was put back, because TMD750_PUT_BACK is not set");
        return Ok(());
    };
    let saved = Path::new(&saved);
    let _turn = turn().await;
    put_back(&mut connected()?, saved, &[]).await?;
    println!("all of {} is put back", saved.display());
    Ok(())
}
