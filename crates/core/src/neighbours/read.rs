//! Reading what a device answers about its neighbours.
//!
//! The two JSON answers and SR Linux's need no guessing. The Cisco ones are
//! text: one block per neighbour, its lines `Key: value`, and a description
//! of several lines that the neighbour wrote itself. The description ends
//! only at the line that follows it on every version (`Time remaining:`,
//! `advertisement version:`), so a neighbour that writes `Local Intf: Gi2` in
//! it does not become an entry of its own.

use serde_json::Value;

use super::{
    clean, port_key, Discovery, Format, Neighbour, Question, MAX_DESCRIPTION, MAX_NEIGHBOURS,
    MAX_TEXT,
};

/// The neighbours in `answer`, what a device showed for `question` (without
/// the echo and the prompt); an error is why there are none to read: what
/// the device said instead, or that the answer is not one this version
/// knows.
pub fn read(question: &Question, answer: &str) -> Result<Vec<Neighbour>, String> {
    let read = match question.answer {
        Format::CiscoLldp => cisco_lldp(answer),
        Format::CiscoCdp => cisco_cdp(answer),
        Format::EosJson => json(answer).and_then(|answer| eos(&answer)),
        Format::JunosJson => json(answer).map(|answer| junos(&answer)),
        Format::SrLinuxJson => json(answer).map(|answer| sr_linux(&answer)),
    };
    let mut found = read.map_err(|why| refusal(answer).unwrap_or(why))?;
    for neighbour in &mut found {
        neighbour.heard = vec![question.about];
        tidy(neighbour);
    }
    found.truncate(MAX_NEIGHBOURS);
    Ok(found)
}

/// What the device said in place of an answer: a line near its start that
/// begins as the refusals of the platforms do.
fn refusal(answer: &str) -> Option<String> {
    const REFUSALS: [&str; 6] = [
        "%",
        "error:",
        "warning:",
        "parsing error:",
        "syntax error",
        "unknown command",
    ];
    answer
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(10)
        .find(|line| {
            let line = line.to_lowercase();
            REFUSALS.iter().any(|start| line.starts_with(start))
        })
        .and_then(|line| clean(line, MAX_TEXT))
}

const NOT_KNOWN: &str = "it answered in a form this version of the app does not read";

/// Makes what a neighbour says of itself fit to be kept and shown.
fn tidy(neighbour: &mut Neighbour) {
    neighbour.local_port = clean(&neighbour.local_port, MAX_TEXT).unwrap_or_default();
    for (text, most) in [
        (&mut neighbour.name, MAX_TEXT),
        (&mut neighbour.port, MAX_TEXT),
        (&mut neighbour.port_description, MAX_TEXT),
        (&mut neighbour.chassis, MAX_TEXT),
        (&mut neighbour.serial, MAX_TEXT),
        (&mut neighbour.hardware, MAX_TEXT),
        (&mut neighbour.description, MAX_DESCRIPTION),
    ] {
        *text = text
            .as_deref()
            .and_then(|text| clean(text, most))
            .filter(|text| !text.eq_ignore_ascii_case("not advertised"));
    }
    let mut addresses: Vec<String> = Vec::new();
    for address in std::mem::take(&mut neighbour.addresses) {
        // An address only: what follows it (`(link-local)`), and anything
        // that is none, is left out.
        let Some(parsed) = address
            .split_whitespace()
            .next()
            .and_then(|first| first.parse::<std::net::IpAddr>().ok())
            .filter(reachable)
        else {
            continue;
        };
        let text = parsed.to_string();
        if !addresses.contains(&text) && addresses.len() < 16 {
            addresses.push(text);
        }
    }
    neighbour.addresses = addresses;
    neighbour.capabilities = neighbour
        .capabilities
        .iter()
        .filter_map(|text| clean(text, 40))
        .take(16)
        .collect();
}

/// Whether a device at `address` could be managed from elsewhere.
fn reachable(address: &std::net::IpAddr) -> bool {
    let link_local = match address {
        std::net::IpAddr::V4(v4) => v4.is_link_local() || v4.is_broadcast(),
        std::net::IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) == 0xfe80,
    };
    !(link_local || address.is_loopback() || address.is_unspecified() || address.is_multicast())
}

/// `line` as `Key: value` with the key `key`, whatever its case: the value.
fn value_of<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let head = line.get(..key.len())?;
    let rest = &line[key.len()..];
    (head.eq_ignore_ascii_case(key))
        .then(|| rest.trim_start().strip_prefix(':'))
        .flatten()
        .map(str::trim)
}

fn some(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_string())
}

/// Whether the device counts what it listed, as it does for none too.
fn counts_entries(line: &str) -> bool {
    let line = line.to_lowercase();
    line.starts_with("total") && line.contains("entries displayed")
}

/// `B,R`, as LLDP's one-letter capabilities.
fn lldp_capabilities(letters: &str) -> Vec<String> {
    letters
        .split([',', ' '])
        .filter(|letter| !letter.is_empty())
        .map(|letter| {
            match letter.to_uppercase().as_str() {
                "R" => "Router",
                "B" => "Bridge",
                "T" => "Telephone",
                "C" => "DOCSIS cable device",
                "W" => "WLAN access point",
                "P" => "Repeater",
                "S" => "Station",
                "O" => "Other",
                _ => letter,
            }
            .to_string()
        })
        .collect()
}

fn cisco_lldp(answer: &str) -> Result<Vec<Neighbour>, String> {
    let mut found: Vec<Neighbour> = Vec::new();
    let mut now: Option<Neighbour> = None;
    let mut description: Option<String> = None;
    let mut counted = false;
    for line in answer.lines().map(str::trim) {
        if let Some(text) = &mut description {
            if value_of(line, "Time remaining").is_none() {
                text.push(' ');
                text.push_str(line);
                continue;
            }
            if let Some(now) = &mut now {
                now.description = description.take();
            }
            continue;
        }
        if counts_entries(line) {
            counted = true;
            continue;
        }
        // The first line of an entry: the port on IOS, where it says it, else
        // the chassis (older IOS, NX-OS).
        let port_first = value_of(line, "Local Intf");
        let chassis = value_of(line, "Chassis id");
        if port_first.is_some()
            || (chassis.is_some() && now.as_ref().is_none_or(|now| now.chassis.is_some()))
        {
            found.extend(now.replace(Neighbour::default()));
        }
        let Some(now) = &mut now else { continue };
        if let Some(port) = port_first.or_else(|| value_of(line, "Local Port id")) {
            now.local_port = port.to_string();
        } else if let Some(chassis) = chassis {
            now.chassis = some(chassis);
        } else if let Some(port) = value_of(line, "Port id") {
            now.port = some(port);
        } else if let Some(text) = value_of(line, "Port Description") {
            now.port_description = some(text);
        } else if let Some(name) = value_of(line, "System Name") {
            now.name = some(name);
        } else if let Some(first) = value_of(line, "System Description") {
            description = Some(first.to_string());
        } else if let Some(letters) = value_of(line, "Enabled Capabilities") {
            if !letters.eq_ignore_ascii_case("not advertised") {
                now.capabilities = lldp_capabilities(letters);
            }
        } else if let Some(address) = ["IP", "IPv4", "IPV6", "Management Address"]
            .iter()
            .chain(&["Management Address IPV6"])
            .find_map(|key| value_of(line, key))
        {
            now.addresses.push(address.to_string());
        }
    }
    if let (Some(now), Some(text)) = (&mut now, description) {
        now.description = some(&text);
    }
    found.extend(now);
    found.retain(|entry| entry.chassis.is_some() || entry.name.is_some());
    if found.is_empty() && !counted && !answer.trim().is_empty() {
        return Err(NOT_KNOWN.into());
    }
    Ok(found)
}

/// A CDP device id: a name, or a name and the serial number (`n9k(FDO1234)`,
/// as NX-OS and CatOS send).
fn device_id(id: &str) -> (Option<String>, Option<String>) {
    if let Some((name, serial)) = id
        .strip_suffix(')')
        .and_then(|id| id.rsplit_once('('))
        .filter(|(_, serial)| {
            serial.len() >= 8 && serial.chars().all(|c| c.is_ascii_alphanumeric())
        })
    {
        return (some(name.trim()), some(serial));
    }
    (some(id), None)
}

fn cisco_cdp(answer: &str) -> Result<Vec<Neighbour>, String> {
    let mut found: Vec<Neighbour> = Vec::new();
    let mut now: Option<Neighbour> = None;
    let mut description: Option<String> = None;
    // Its management addresses come after the port's: they go first.
    let mut managed = 0;
    let mut managing = false;
    let mut counted = false;
    for line in answer.lines().map(str::trim) {
        if let Some(text) = &mut description {
            if value_of(line, "advertisement version").is_none() {
                text.push(' ');
                text.push_str(line);
                continue;
            }
            if let Some(now) = &mut now {
                now.description = description.take();
            }
            continue;
        }
        if counts_entries(&line.replace("cdp ", "")) {
            counted = true;
            continue;
        }
        if let Some(id) = value_of(line, "Device ID") {
            let (name, serial) = device_id(id);
            let entry = Neighbour {
                name,
                serial,
                ..Neighbour::default()
            };
            found.extend(now.replace(entry));
            (managed, managing) = (0, false);
            continue;
        }
        let Some(now) = &mut now else { continue };
        if let Some(hardware) = value_of(line, "Platform") {
            let (hardware, capabilities) = hardware
                .split_once(',')
                .map_or((hardware, ""), |(hardware, rest)| (hardware, rest.trim()));
            now.hardware = some(hardware.trim());
            now.capabilities = value_of(capabilities, "Capabilities")
                .unwrap_or_default()
                .split_whitespace()
                .map(str::to_string)
                .collect();
        } else if let Some(ports) = value_of(line, "Interface") {
            let (local, remote) = ports.split_once(',').unwrap_or((ports, ""));
            now.local_port = local.trim().to_string();
            now.port = value_of(remote.trim(), "Port ID (outgoing port)").and_then(some);
        } else if value_of(line, "Version").is_some() {
            description = Some(String::new());
        } else if ["Management address(es)", "Mgmt address(es)"]
            .iter()
            .any(|key| value_of(line, key).is_some())
        {
            managing = true;
        } else if let Some(address) = ["IP address", "IPv4 address", "IPv6 address"]
            .iter()
            .find_map(|key| value_of(line, key))
        {
            if managing {
                now.addresses.insert(managed, address.to_string());
                managed += 1;
            } else {
                now.addresses.push(address.to_string());
            }
        }
    }
    if let (Some(now), Some(text)) = (&mut now, description) {
        now.description = some(&text);
    }
    found.extend(now);
    found.retain(|entry| entry.name.is_some() || entry.serial.is_some());
    if found.is_empty() && !counted && !answer.trim().is_empty() {
        return Err(NOT_KNOWN.into());
    }
    Ok(found)
}

/// The first JSON object in `answer`: a log message may stand before or after
/// it, and Junos's `{master:0}` after it.
fn json(answer: &str) -> Result<Value, String> {
    // Junos and SR Linux may show nothing at all for no neighbour.
    if answer.trim().is_empty() {
        return Ok(Value::Null);
    }
    answer
        .match_indices('{')
        // Not every brace of a long answer that is none.
        .take(20)
        .find_map(|(from, _)| {
            serde_json::Deserializer::from_str(&answer[from..])
                .into_iter::<Value>()
                .next()?
                .ok()
        })
        .ok_or_else(|| NOT_KNOWN.to_string())
}

/// The member `key` of `object`, whatever module name stands before it
/// (`srl_nokia-system:system`).
fn member<'a>(object: &'a Value, key: &str) -> Option<&'a Value> {
    let object = object.as_object()?;
    object.get(key).or_else(|| {
        object
            .iter()
            .find(|(name, _)| name.rsplit_once(':').is_some_and(|(_, name)| name == key))
            .map(|(_, value)| value)
    })
}

/// The entries of a list; one that stands alone counts as a list of one.
fn entries(value: Option<&Value>) -> Vec<&Value> {
    match value {
        Some(Value::Array(list)) => list.iter().collect(),
        Some(Value::Null) | None => Vec::new(),
        Some(one) => vec![one],
    }
}

/// The text of `object`'s member `key`; Junos wraps each: `[{"data": "x"}]`.
fn text(object: &Value, key: &str) -> Option<String> {
    match entries(member(object, key)).first()? {
        Value::String(text) => some(text),
        Value::Number(number) => Some(number.to_string()),
        wrapped => wrapped.get("data")?.as_str().and_then(some),
    }
}

fn eos(answer: &Value) -> Result<Vec<Neighbour>, String> {
    if let Some(error) = entries(member(answer, "errors")).first() {
        return Err(error
            .as_str()
            .and_then(|error| clean(error, MAX_TEXT))
            .unwrap_or_else(|| NOT_KNOWN.into()));
    }
    let ports = member(answer, "lldpNeighbors")
        .and_then(Value::as_object)
        .ok_or(NOT_KNOWN)?;
    let mut found = Vec::new();
    for (port, on_it) in ports {
        for entry in entries(member(on_it, "lldpNeighborInfo")) {
            let interface = member(entry, "neighborInterfaceInfo").unwrap_or(&Value::Null);
            found.push(Neighbour {
                local_port: port.clone(),
                name: text(entry, "systemName"),
                port: text(interface, "interfaceId_v2")
                    .or_else(|| text(interface, "interfaceId"))
                    .map(|port| port.trim_matches('"').to_string()),
                port_description: text(interface, "interfaceDescription"),
                chassis: text(entry, "chassisId"),
                addresses: entries(member(entry, "managementAddresses"))
                    .into_iter()
                    .filter_map(|address| text(address, "address"))
                    .collect(),
                description: text(entry, "systemDescription"),
                capabilities: member(entry, "systemCapabilities")
                    .and_then(Value::as_object)
                    .into_iter()
                    .flatten()
                    .filter(|(_, enabled)| **enabled == Value::Bool(true))
                    .map(|(name, _)| capitalised(name))
                    .collect(),
                ..Neighbour::default()
            });
        }
    }
    found.sort_by_key(|entry| natural(&entry.local_port));
    Ok(found)
}

/// Junos's list has no management address and no description.
fn junos(answer: &Value) -> Vec<Neighbour> {
    let mut found = Vec::new();
    for list in entries(member(answer, "lldp-neighbors-information")) {
        for entry in entries(member(list, "lldp-neighbor-information")) {
            let remote_id = text(entry, "lldp-remote-port-id");
            let remote_text = text(entry, "lldp-remote-port-description");
            found.push(Neighbour {
                local_port: text(entry, "lldp-local-port-id")
                    .or_else(|| text(entry, "lldp-local-interface"))
                    .unwrap_or_default(),
                name: text(entry, "lldp-remote-system-name"),
                // It gives one or the other, by the version and the kind.
                port: remote_id.clone().or_else(|| remote_text.clone()),
                port_description: remote_text.filter(|_| remote_id.is_some()),
                chassis: text(entry, "lldp-remote-chassis-id"),
                ..Neighbour::default()
            });
        }
    }
    found
}

fn sr_linux(answer: &Value) -> Vec<Neighbour> {
    let lldp = member(answer, "system")
        .and_then(|system| member(system, "lldp"))
        .unwrap_or(&Value::Null);
    let mut found = Vec::new();
    for interface in entries(member(lldp, "interface")) {
        for entry in entries(member(interface, "neighbor")) {
            found.push(Neighbour {
                local_port: text(interface, "name").unwrap_or_default(),
                name: text(entry, "system-name"),
                port: text(entry, "port-id"),
                port_description: text(entry, "port-description"),
                chassis: text(entry, "chassis-id"),
                addresses: entries(member(entry, "management-address"))
                    .into_iter()
                    .filter_map(|address| text(address, "address"))
                    .collect(),
                description: text(entry, "system-description"),
                capabilities: entries(member(entry, "capability"))
                    .into_iter()
                    .filter(|one| member(one, "enabled") == Some(&Value::Bool(true)))
                    .filter_map(|one| text(one, "name"))
                    .map(|name| {
                        let name = name.rsplit(':').next().unwrap_or(&name);
                        capitalised(&name.to_lowercase().replace('_', " "))
                    })
                    .collect(),
                ..Neighbour::default()
            });
        }
    }
    found
}

fn capitalised(word: &str) -> String {
    let mut chars = word.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// What sorts `Ethernet2` before `Ethernet10`.
pub(super) fn natural(port: &str) -> Vec<(String, u64)> {
    let mut parts = Vec::new();
    let mut rest = port;
    while !rest.is_empty() {
        let digits = rest
            .find(|c: char| c.is_ascii_digit())
            .unwrap_or(rest.len());
        let (word, after) = rest.split_at(digits);
        let end = after
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(after.len());
        let (number, next) = after.split_at(end);
        parts.push((word.to_lowercase(), number.parse().unwrap_or(0)));
        rest = next;
    }
    parts
}

/// The answers to all questions as one list: a neighbour that LLDP and CDP
/// both told of on the same port is one entry, with what either says.
pub(super) fn merged(answers: Vec<Vec<Neighbour>>) -> Vec<Neighbour> {
    let mut all: Vec<Neighbour> = Vec::new();
    for answer in answers {
        // Only what another command told of: two entries of one answer are
        // two neighbours.
        let before = all.len();
        for entry in answer {
            let same = all[..before]
                .iter()
                .position(|known| one_neighbour(known, &entry));
            match same {
                Some(at) => fill(&mut all[at], entry),
                None => all.push(entry),
            }
        }
    }
    all.sort_by_key(|entry| natural(&port_key(&entry.local_port)));
    all.truncate(MAX_NEIGHBOURS);
    all
}

/// Whether two entries of one device are the same neighbour on the same port.
fn one_neighbour(a: &Neighbour, b: &Neighbour) -> bool {
    let (Some(name_a), Some(name_b)) = (&a.name, &b.name) else {
        return false;
    };
    let same_port = match (&a.port, &b.port) {
        (Some(a), Some(b)) => port_key(a) == port_key(b),
        _ => true,
    };
    !a.local_port.is_empty()
        && port_key(&a.local_port) == port_key(&b.local_port)
        && super::compare::one_device_name(name_a, name_b)
        && same_port
}

fn fill(known: &mut Neighbour, more: Neighbour) {
    for (have, new) in [
        (&mut known.port, more.port),
        (&mut known.port_description, more.port_description),
        (&mut known.chassis, more.chassis),
        (&mut known.serial, more.serial),
        (&mut known.hardware, more.hardware),
        (&mut known.description, more.description),
    ] {
        if have.is_none() {
            *have = new;
        }
    }
    // The longer name has the domain.
    if let Some(name) = more.name {
        if known.name.as_ref().is_none_or(|had| had.len() < name.len()) {
            known.name = Some(name);
        }
    }
    if known.capabilities.is_empty() {
        known.capabilities = more.capabilities;
    }
    for address in more.addresses {
        if !known.addresses.contains(&address) {
            known.addresses.push(address);
        }
    }
    for heard in more.heard {
        if !known.heard.contains(&heard) {
            known.heard.push(heard);
        }
    }
    // The long form of the port: `GigabitEthernet1`, not `Gi1`.
    if known.local_port.len() < more.local_port.len() {
        known.local_port = more.local_port;
    }
}

/// What a host answered to all its questions: its neighbours, and which
/// questions it did not answer and why. An error when it answered none.
pub(crate) fn answers(
    asked: Vec<(Question, String)>,
) -> Result<(Vec<Neighbour>, Vec<String>), String> {
    let mut found = Vec::new();
    let mut notes = Vec::new();
    for (question, answer) in asked {
        match read(&question, &answer) {
            Ok(neighbours) => found.push(neighbours),
            Err(why) => notes.push(format!("{}: {why}", question.about.name())),
        }
    }
    if found.is_empty() {
        return Err(format!(
            "it did not tell of its neighbours ({})",
            notes.join("; ")
        ));
    }
    Ok((merged(found), notes))
}

impl Neighbour {
    /// Whether both LLDP and CDP told of it.
    pub fn heard_by(&self, discovery: Discovery) -> bool {
        self.heard.contains(&discovery)
    }
}
