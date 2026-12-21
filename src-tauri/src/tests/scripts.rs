//! Live sessions for scripts as the app runs them (#161): the app's agent
//! offers them, but only to a running job's processes with its token; a
//! window can never send input as a script; nothing is granted until the
//! user says so.

use enodix_core::credentials::{AgentEndpoint, AgentSessions, REFUSED};
use serde_json::json;

use super::app::TestApp;

#[test]
fn a_program_outside_every_job_gets_no_session_and_nobody_is_asked() {
    let app = TestApp::start();
    let endpoint = AgentEndpoint::for_data_folder(app.data_folder());
    let sessions = AgentSessions::connect_with(&endpoint, None)
        .unwrap()
        .expect("the app's agent listens");
    assert_eq!(sessions.list().unwrap_err().to_string(), REFUSED);
    assert_eq!(
        sessions.ask(&["r1".into()]).unwrap_err().to_string(),
        REFUSED
    );
    assert_eq!(
        sessions.send(1, "echo x", true).unwrap_err().to_string(),
        REFUSED
    );
    assert_eq!(app.call("script_session_questions", json!({})), json!([]));
    assert_eq!(app.call("script_session_grants", json!({})), json!([]));
    assert_eq!(
        app.call(
            "script_session_answer",
            json!({ "id": 1, "allow": true, "sessions": [1] })
        ),
        json!(false)
    );
    assert_eq!(
        app.call(
            "script_session_revoke",
            json!({ "run": 1, "session": null })
        ),
        json!(false)
    );
}

#[test]
fn a_window_cannot_send_input_as_a_script() {
    let app = TestApp::start();
    let refused = app
        .invoke(
            "session_input",
            json!({ "id": 1, "data": b"x", "origin": "script", "paste": null, "token": null }),
        )
        .unwrap_err();
    assert!(refused.to_string().contains("script"), "{refused}");
}
