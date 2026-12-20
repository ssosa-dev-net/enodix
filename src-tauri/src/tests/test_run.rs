//! A run started with `--smoke` (#98): the interface asks `smoke_run` and
//! shows a banner for the whole run. Which variables such a run honours is
//! the core's (`enodix_core::launch`, `crates/core/tests/launch.rs`).

use serde_json::{json, Value};

use super::app::TestApp;

#[test]
fn a_run_started_without_smoke_shows_no_banner() {
    let app = TestApp::start();

    assert_eq!(app.invoke("smoke_run", json!({})), Ok(Value::Bool(false)));
}

#[test]
fn a_run_started_with_smoke_says_so_to_every_window() {
    let app = TestApp::with_launch(|launch| launch.smoke = true);

    assert_eq!(app.invoke("smoke_run", json!({})), Ok(Value::Bool(true)));
}
