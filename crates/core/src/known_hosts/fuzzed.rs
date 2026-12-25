//! Known-hosts files with a fuzzer's lines in them ([`crate::fuzzing`]).

use super::*;
use crate::fuzzing::Script;

/// The key that a script's lines may name, and one that is presented.
const KEYS: [&str; 2] = [
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAABAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4f",
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIB8eHRwbGhkYFxYVFBMSERAPDg0MCwoJCAcGBQQDAgEA",
];

/// `r1.lab`, as OpenSSH hashes a name.
const HASHED: &str = "|1|AQIDBAUGBwgJCgsMDQ4PEBESExQ=|wej/4NCvhF38Eq06V2Ja/+XAtxQ=";

/// What is known of the device's keys, or that it cannot be told.
type Known = (
    Result<HostKeyStatus, KnownHostsError>,
    Result<Vec<PublicKey>, KnownHostsError>,
    Result<Vec<PublicKey>, KnownHostsError>,
);

fn known(hosts: &KnownHosts, (host, port): (&str, u16), key: &PublicKey) -> Known {
    (
        hosts.check(host, port, key),
        hosts.trusted(host, port),
        hosts.vouching_authorities(host, port),
    )
}

/// `line` without the byte order marks and blanks it starts with, and
/// without the blanks at its end.
fn unmarked(line: &str) -> &str {
    line.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
        .trim_end()
}

pub(crate) fn known_hosts(data: &[u8], folder: &Path) {
    let mut script = Script::new(data);
    let port = [22, 2222][usize::from(script.byte() & 1)];
    let mut files = Vec::new();
    for name in [FILE_NAME, CERTIFICATES_FILE_NAME, FAILED_UPLOADS_FILE_NAME] {
        let text = String::from_utf8_lossy(&script.chunk()).into_owned();
        fs::write(folder.join(name), &text).unwrap();
        files.push(text);
    }
    let hosts = KnownHosts::in_data_folder(folder);
    let key: PublicKey = KEYS[0].parse().unwrap();
    let other: PublicKey = KEYS[1].parse().unwrap();
    let (device, neighbour) = (("R1.lab", port), ("r2.lab", port));

    let lines = || files[0].lines().map(unmarked);
    let before = known(&hosts, neighbour, &key);
    let (status, trusted, authorities) = known(&hosts, device, &key);
    if let (Ok(status), Ok(trusted), Ok(revoked)) =
        (&status, &trusted, hosts.revoked(device.0, port))
    {
        // The two ways of asking agree, and a revoked key is never trusted.
        assert_eq!(
            *status == HostKeyStatus::Trusted && !is_in(&revoked, &key),
            is_in(trusted, &key)
        );
        assert!(trusted.iter().all(|key| !is_in(&revoked, key)));
        if let Ok(authorities) = &authorities {
            assert!(authorities.iter().all(|key| !is_in(&revoked, key)));
        }
    }

    // A line for the device is found, its name hashed or not.
    let named = |line: &str| {
        line.strip_suffix(KEYS[0])
            .is_some_and(|name| ["r1.lab ", &format!("{HASHED} ")].contains(&name))
    };
    if port == 22 && lines().any(named) {
        assert!(matches!(status, Err(_) | Ok(HostKeyStatus::Trusted)));
    }
    // So is one that revokes its key.
    let revoked = format!("@revoked r1.lab {}", KEYS[0]);
    if port == 22 && lines().any(|line| line == revoked) {
        let revoked = hosts.revoked(device.0, port);
        assert!(revoked.is_err() || is_in(&revoked.unwrap(), &key));
    }

    // A key is trusted once it was said yes to, and it alone; nothing else
    // that is known changes.
    hosts.remember(device.0, port, &key).unwrap();
    assert_eq!(
        hosts.check(device.0, port, &key),
        Ok(HostKeyStatus::Trusted)
    );
    let stored = vec![HostKey::of(&key)];
    assert_eq!(
        hosts.check(device.0, port, &other),
        Ok(HostKeyStatus::Changed { stored })
    );
    assert_eq!(known(&hosts, neighbour, &key), before);
    let saved = fs::read_to_string(folder.join(FILE_NAME)).unwrap();
    let other = |line| matches!(Line::parse(line), Line::Other(_)).then_some(line);
    assert!(
        lines()
            .filter_map(other)
            .eq(saved.lines().map(unmarked).filter_map(other)),
        "{saved:?}"
    );

    let certificate = CertificateFingerprint::of(b"r1");
    let before = hosts.trusted_certificate(neighbour.0, port);
    let _ = hosts.trusted_certificate(device.0, port);
    hosts
        .remember_certificate(device.0, port, &certificate)
        .unwrap();
    assert_eq!(
        hosts.trusted_certificate(device.0, port),
        Ok(Some(certificate))
    );
    assert_eq!(hosts.trusted_certificate(neighbour.0, port), before);

    let before = hosts.failed_uploads(neighbour.0, port);
    let sent = Sent {
        path: "flash:image.bin".into(),
        size: 1,
        modified: None,
        checking: false,
        cut_short: false,
    };
    hosts.note_failed_upload(device.0, port, sent).unwrap();
    let noted = hosts.failed_uploads(device.0, port).unwrap();
    assert_eq!(noted.last().unwrap().path, "flash:image.bin");
    hosts
        .forget_failed_upload(device.0, port, "flash:image.bin")
        .unwrap();
    let left = hosts.failed_uploads(device.0, port).unwrap();
    assert!(left.iter().all(|upload| upload.path != "flash:image.bin"));
    assert_eq!(hosts.failed_uploads(neighbour.0, port), before);

    for entry in fs::read_dir(folder).unwrap() {
        fs::remove_file(entry.unwrap().path()).unwrap();
    }
}
