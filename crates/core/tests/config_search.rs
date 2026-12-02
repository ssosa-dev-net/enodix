//! Searching the latest configuration of every host and comparing two
//! hosts' latest versions (#163), through the config store's public API.

use std::fs;

use enodix_core::configs::{
    ConfigError, ConfigSearch, ConfigStore, SEARCH_LIMIT, VERSION_EXTENSION,
};
use enodix_core::diff::DiffLine;
use enodix_core::workspace::HostId;
use tempfile::TempDir;

fn search(query: &str) -> ConfigSearch {
    ConfigSearch {
        query: query.into(),
        ..ConfigSearch::default()
    }
}

fn hosts() -> (HostId, HostId, HostId) {
    (
        HostId::new("Site/r1.yaml"),
        HostId::new("Site/r2.yaml"),
        HostId::new("Site/none.yaml"),
    )
}

/// r1 changed its access list since its first version; r2 has it as the
/// newest still; `none` has nothing backed up.
fn kept(temp: &TempDir) -> ConfigStore {
    let configs = ConfigStore::new(temp.path());
    let (r1, r2, _) = hosts();
    configs
        .save(
            "ws",
            &r1,
            "hostname r1\nip access-list extended OLD-LIST\n permit ip any any\n",
            None,
        )
        .unwrap();
    configs
        .save(
            "ws",
            &r1,
            "hostname r1\nip access-list extended EDGE-IN\n permit tcp any any eq 22\n deny ip any any\nend\n",
            None,
        )
        .unwrap();
    configs
        .save(
            "ws",
            &r2,
            "hostname r2\nip access-list extended edge-in\n permit ip any any\nend\n",
            None,
        )
        .unwrap();
    configs
}

#[tokio::test]
async fn a_search_finds_a_line_in_every_hosts_latest_configuration() {
    let temp = TempDir::new().unwrap();
    let configs = kept(&temp);
    let (r1, r2, none) = hosts();

    let found = configs
        .search("ws", &[r1.clone(), r2.clone(), none], search("edge-in"))
        .await
        .unwrap();

    // Case is ignored by default; both hosts, in the order given.
    let seen: Vec<(&HostId, usize, &str)> = found
        .matches
        .iter()
        .map(|m| (&m.host, m.line, m.text.as_str()))
        .collect();
    assert_eq!(
        seen,
        [
            (&r1, 2, "ip access-list extended EDGE-IN"),
            (&r2, 2, "ip access-list extended edge-in"),
        ]
    );
    assert!(!found.capped);
    // The host without versions is not counted.
    assert_eq!(found.hosts_searched, 2);
    assert!(found.unreadable.is_empty());

    // A few lines around the match.
    let first = &found.matches[0];
    assert_eq!(first.before, ["hostname r1"]);
    assert_eq!(
        first.after,
        [" permit tcp any any eq 22", " deny ip any any"]
    );
}

#[tokio::test]
async fn a_search_reads_only_the_newest_version_of_each_host() {
    let temp = TempDir::new().unwrap();
    let configs = kept(&temp);
    let (r1, r2, _) = hosts();

    // OLD-LIST was in r1's first version only.
    let found = configs
        .search("ws", &[r1.clone(), r2], search("OLD-LIST"))
        .await
        .unwrap();
    assert!(found.matches.is_empty());
    // The version searched is the newest.
    let newest = configs.versions("ws", &r1).unwrap()[0].id.clone();
    let found = configs
        .search("ws", &[r1], search("EDGE-IN"))
        .await
        .unwrap();
    assert_eq!(found.matches[0].version, newest);
}

#[tokio::test]
async fn a_search_never_reads_a_file_that_is_not_a_version() {
    let temp = TempDir::new().unwrap();
    let configs = kept(&temp);
    let (r1, _, _) = hosts();
    let folder = configs.host_folder("ws", &r1).unwrap();
    // Not named like a version: a note, and a text that sorts after.
    fs::write(folder.join("notes.txt"), "secret-marker\n").unwrap();
    fs::write(folder.join(".unchanged"), "secret-marker\n").unwrap();
    fs::write(
        folder.join(format!("zzz.{VERSION_EXTENSION}.bak")),
        "secret-marker\n",
    )
    .unwrap();

    let found = configs
        .search("ws", &[r1], search("secret-marker"))
        .await
        .unwrap();
    assert!(found.matches.is_empty());
}

#[tokio::test]
async fn a_search_is_literal_unless_it_is_a_regular_expression() {
    let temp = TempDir::new().unwrap();
    let configs = kept(&temp);
    let (r1, r2, _) = hosts();
    let both = [r1, r2];

    // Literally, "." and "|" are characters.
    let literal = configs
        .search("ws", &both, search("any any eq|deny"))
        .await
        .unwrap();
    assert!(literal.matches.is_empty());
    let dot = configs.search("ws", &both, search("r.")).await.unwrap();
    assert!(dot.matches.is_empty());

    let regex = configs
        .search(
            "ws",
            &both,
            ConfigSearch {
                regex: true,
                ..search("eq 22$|^ deny")
            },
        )
        .await
        .unwrap();
    let lines: Vec<usize> = regex.matches.iter().map(|m| m.line).collect();
    assert_eq!(lines, [3, 4]);

    // Case counts when asked.
    let exact = configs
        .search(
            "ws",
            &both,
            ConfigSearch {
                case_sensitive: true,
                ..search("edge-in")
            },
        )
        .await
        .unwrap();
    assert_eq!(exact.matches.len(), 1);
    assert_eq!(exact.matches[0].host, both[1]);

    // A pattern that cannot be used, and nothing to search for, are errors.
    let bad = configs
        .search(
            "ws",
            &both,
            ConfigSearch {
                regex: true,
                ..search("(")
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(bad, ConfigError::SearchPattern(_)));
    assert!(bad.to_string().starts_with("the search cannot be used: "));
    let empty = configs.search("ws", &both, search("")).await.unwrap_err();
    assert_eq!(empty.to_string(), "there is nothing to search for");
}

#[tokio::test]
async fn a_file_that_is_no_version_is_never_the_newest() {
    let temp = TempDir::new().unwrap();
    let configs = ConfigStore::new(temp.path());
    let (r1, r2, _) = hosts();
    configs.save("ws", &r2, "hostname r2\n", None).unwrap();
    // Only a stray note in r1's folder.
    let folder = configs.host_folder("ws", &r1).unwrap();
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        folder.join(format!("notes.{VERSION_EXTENSION}")),
        "hostname notes\n",
    )
    .unwrap();

    let both = [r1.clone(), r2.clone()];
    let found = configs
        .search("ws", &both, search("hostname"))
        .await
        .unwrap();
    assert_eq!(found.hosts_searched, 1);
    assert_eq!(found.matches.len(), 1);
    assert_eq!(found.matches[0].host, r2);
    assert!(matches!(
        configs.compare_hosts("ws", &r1, &r2),
        Err(ConfigError::NoVersions(_))
    ));
}

#[tokio::test]
async fn a_search_stops_at_its_limit_and_says_so() {
    let temp = TempDir::new().unwrap();
    let configs = ConfigStore::new(temp.path());
    let host = HostId::new("big.yaml");
    let text: String = (1..=SEARCH_LIMIT + 50)
        .map(|n| format!("interface Vlan{n}\n"))
        .collect();
    configs.save("ws", &host, &text, None).unwrap();

    let found = configs
        .search("ws", std::slice::from_ref(&host), search("vlan"))
        .await
        .unwrap();
    assert_eq!(found.matches.len(), SEARCH_LIMIT);
    assert!(found.capped);

    let few = configs
        .search(
            "ws",
            std::slice::from_ref(&host),
            ConfigSearch {
                limit: 3,
                context: 0,
                ..search("vlan")
            },
        )
        .await
        .unwrap();
    assert_eq!(few.matches.len(), 3);
    assert!(few.capped);
    assert!(few.matches[0].before.is_empty() && few.matches[0].after.is_empty());

    // Exactly as many matches as the limit is not capped.
    let exact = configs
        .search(
            "ws",
            &[host],
            ConfigSearch {
                limit: 3,
                regex: true,
                ..search("Vlan1$|Vlan2$|Vlan3$")
            },
        )
        .await
        .unwrap();
    assert_eq!(exact.matches.len(), 3);
    assert!(!exact.capped);
}

#[test]
fn two_hosts_are_compared_by_their_latest_versions() {
    let temp = TempDir::new().unwrap();
    let configs = kept(&temp);
    let (r1, r2, none) = hosts();

    let comparison = configs.compare_hosts("ws", &r1, &r2).unwrap();
    assert_eq!(
        comparison.old_version,
        configs.versions("ws", &r1).unwrap()[0].id
    );
    assert_eq!(
        comparison.new_version,
        configs.versions("ws", &r2).unwrap()[0].id
    );
    let changed = |kind: fn(&DiffLine) -> Option<&str>| -> Vec<String> {
        comparison
            .lines
            .iter()
            .filter_map(kind)
            .map(String::from)
            .collect()
    };
    let removed = changed(|line| match line {
        DiffLine::Removed { text, .. } => Some(text),
        _ => None,
    });
    let added = changed(|line| match line {
        DiffLine::Added { text, .. } => Some(text),
        _ => None,
    });
    // r1's first version (OLD-LIST) is not what was compared.
    assert!(removed.contains(&"hostname r1".to_string()));
    assert!(removed.contains(&" deny ip any any".to_string()));
    assert!(added.contains(&"hostname r2".to_string()));
    assert!(!removed.iter().chain(&added).any(|l| l.contains("OLD-LIST")));

    // A host with nothing kept cannot be compared.
    assert!(matches!(
        configs.compare_hosts("ws", &r1, &none),
        Err(ConfigError::NoVersions(host)) if host == none
    ));
}
