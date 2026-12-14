//! What the system ssh tab asks the client before it starts it (#408):
//! `ssh -Q cipher|mac|kex|key`, which decides the outdated algorithms it
//! is allowed. A stand-in client (`support::ssh_client`) answers late,
//! never, or not at all for one list, and notes how often it was run.

mod support;

use std::time::{Duration, Instant};

use enodix_core::session::{
    ask_client_algorithms, ask_client_algorithms_within, legacy_options, QUERY_LIMIT,
};
use support::ssh_client::{FakeSshClient, NEVER};
use tempfile::TempDir;

fn option<'a>(options: &'a [(&'static str, String)], name: &str) -> Option<&'a str> {
    options
        .iter()
        .find(|(option, _)| *option == name)
        .map(|(_, value)| value.as_str())
}

/// A client slow to start (an antivirus scanning it, a cold disk) answers
/// after the 10 s the tab used to give it: the answer is still taken, and
/// the outdated algorithms are passed.
#[tokio::test]
async fn a_client_that_answers_late_still_gives_its_algorithms() {
    assert!(QUERY_LIMIT >= Duration::from_secs(30));
    let folder = TempDir::new().unwrap();
    let client = FakeSshClient::answering_after(folder.path(), 12, None);
    let answer = ask_client_algorithms(Some(&client.program())).await;
    assert_eq!(answer.unasked, None);
    let options = legacy_options(&answer);
    assert_eq!(
        option(&options, "KexAlgorithms"),
        Some("+diffie-hellman-group14-sha1")
    );
    assert_eq!(option(&options, "Ciphers"), Some("+aes128-cbc"));
}

/// A client that never answers is given up on at the limit, with each list
/// missing and the reason in plain words; it is asked again next time.
#[tokio::test]
async fn a_client_that_never_answers_is_given_up_on_and_says_why() {
    let folder = TempDir::new().unwrap();
    let client = FakeSshClient::answering_after(folder.path(), NEVER, None);
    let started = Instant::now();
    let answer =
        ask_client_algorithms_within(Some(&client.program()), Duration::from_secs(2)).await;
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(
        (&answer.cipher, &answer.mac, &answer.kex, &answer.key),
        (&None, &None, &None, &None)
    );
    assert!(legacy_options(&answer).is_empty());
    let why = answer.unasked.as_deref().unwrap();
    assert!(
        why.contains("ssh -Q kex did not answer within 2 s"),
        "{why}"
    );
    assert_eq!(client.runs(), 4);

    // Not kept: the next tab asks again (and gets it this time).
    client.replace(0, None, "");
    let again =
        ask_client_algorithms_within(Some(&client.program()), Duration::from_secs(20)).await;
    assert_eq!(again.unasked, None);
    assert!(again.kex.is_some());
}

/// A whole answer is kept for the run: the next tab does not run the client
/// again, until the client's file changes or another client is found.
#[tokio::test]
async fn a_whole_answer_is_kept_until_the_client_changes() {
    let folder = TempDir::new().unwrap();
    let client = FakeSshClient::answering_after(folder.path(), 0, None);
    let first = ask_client_algorithms(Some(&client.program())).await;
    assert_eq!(first.unasked, None);
    assert_eq!(client.runs(), 4);
    let second = ask_client_algorithms(Some(&client.program())).await;
    assert_eq!(second, first);
    assert_eq!(client.runs(), 4, "the kept answer was not used");

    // Replaced in place (an upgrade): asked again.
    client.replace(0, None, "upgraded");
    let third = ask_client_algorithms(Some(&client.program())).await;
    assert_eq!(third.unasked, None);
    assert_eq!(client.runs(), 8);

    // Another client at another path: asked, whatever was kept for the first.
    let elsewhere = TempDir::new().unwrap();
    let other = FakeSshClient::answering_after(elsewhere.path(), 0, None);
    ask_client_algorithms(Some(&other.program())).await;
    assert_eq!(other.runs(), 4);
    assert_eq!(client.runs(), 8);
}

/// A list the client could not give leaves only its option out, says which
/// and why, and the answer is not kept.
#[tokio::test]
async fn a_failed_list_is_said_and_not_kept() {
    let folder = TempDir::new().unwrap();
    let client = FakeSshClient::answering_after(folder.path(), 0, Some("kex"));
    let answer = ask_client_algorithms(Some(&client.program())).await;
    assert_eq!(answer.kex, None);
    assert!(answer.cipher.is_some());
    let why = answer.unasked.as_deref().unwrap();
    assert!(why.starts_with("ssh -Q kex failed"), "{why}");
    let options = legacy_options(&answer);
    assert_eq!(option(&options, "KexAlgorithms"), None);
    assert_eq!(option(&options, "Ciphers"), Some("+aes128-cbc"));
    ask_client_algorithms(Some(&client.program())).await;
    assert_eq!(client.runs(), 8);
}
