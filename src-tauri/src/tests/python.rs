//! The Python setup's commands: what the interface is told of the setup.

use enodix_core::python::setup_minimum_here;
use serde_json::json;

use super::app::TestApp;

#[test]
fn the_status_says_the_oldest_python_the_setup_takes_here() {
    let app = TestApp::start();
    let view = app.invoke("python_status", json!({})).unwrap();
    let minimum = setup_minimum_here();
    assert_eq!(
        view["setupMinimum"],
        json!({ "major": minimum.major, "minor": minimum.minor, "patch": minimum.patch }),
        "{view}"
    );
}
