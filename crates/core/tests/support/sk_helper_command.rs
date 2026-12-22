//! A stand-in for OpenSSH's `ssh-sk-helper` (#124): the tests put a copy of
//! it in a folder of their own and tell the app it is there
//! (`tests/security_key_helper.rs`). No test ever runs the real one.
//!
//! It reads one request from its standard input as OpenSSH 8.2 and later
//! write it, strictly: anything amiss ends it with a word on its standard
//! error, as the real one does. `answer.txt` beside it says what it does:
//!
//! | text          | effect                                              |
//! |---------------|-----------------------------------------------------|
//! | `sign`        | signs with the key in `device`, beside it             |
//! | `pin <pin>`   | the same with that PIN; error 43 with another or none |
//! | `error <n>`   | answers that error, with a line in its log            |
//! | `raw <hex>`   | writes these bytes                                    |
//! | `flood`       | writes without end                                    |
//! | `hang`        | never answers                                         |
//! | `nothing`     | ends without an answer                                |
//!
//! Each run leaves its process id in `running`.
//!
//! Built only for the tests (`CARGO_BIN_EXE_...`); never shipped.

use std::fs;
use std::io::{Read, Write};

use russh::keys::signature::Signer;
use russh::keys::ssh_encoding::{Decode, Encode, Reader};
use russh::keys::ssh_key::private::KeypairData;
use russh::keys::ssh_key::Signature;
use russh::keys::{Algorithm, PrivateKey};
use sha2::{Digest, Sha256};

const VERSION: u8 = 5;
const ERROR: u32 = 0;
const SIGN: u32 = 1;
const WRONG_PIN: u32 = 43;

struct Request {
    key: KeypairData,
    data: Vec<u8>,
    pin: String,
}

fn main() {
    let program = std::env::current_exe().expect("a program has a path");
    let folder = program.parent().expect("a program is in a folder");
    fs::write(folder.join("running"), std::process::id().to_string()).expect("it is noted");
    let request = match read_request() {
        Ok(request) => request,
        Err(what) => {
            eprintln!("ssh-sk-helper: {what}");
            std::process::exit(255);
        }
    };
    let does = fs::read_to_string(folder.join("answer.txt")).expect("the stand-in has a script");
    let (does, more) = does.trim().split_once(' ').unwrap_or((does.trim(), ""));
    let sign = || {
        let device = fs::read_to_string(folder.join("device")).expect("the device is there");
        let device = PrivateKey::from_openssh(&device).expect("the device is a key");
        signature(&device, &request)
    };
    match does {
        "sign" => answer(SIGN, &sign()),
        "pin" if request.pin == more => answer(SIGN, &sign()),
        "pin" => error(WRONG_PIN),
        "error" => {
            eprintln!("internal: the stand-in was told to fail");
            error(more.parse().expect("a number"));
        }
        "raw" => {
            let bytes: Vec<u8> = more
                .as_bytes()
                .chunks(2)
                .map(|two| u8::from_str_radix(std::str::from_utf8(two).unwrap(), 16).unwrap())
                .collect();
            write(&bytes);
        }
        "flood" => {
            let block = [0; 4096];
            while std::io::stdout().write_all(&block).is_ok() {}
        }
        "hang" => std::thread::sleep(std::time::Duration::from_secs(600)),
        "nothing" => {}
        other => panic!("the stand-in does not know {other}"),
    }
}

/// The one request on the standard input, which ends with it.
fn read_request() -> Result<Request, String> {
    let bad = |what: &str| format!("bad {what}");
    let mut input = Vec::new();
    std::io::stdin()
        .read_to_end(&mut input)
        .map_err(|error| error.to_string())?;
    let mut reader = input.as_slice();
    let mut frame = Vec::<u8>::decode(&mut reader).map_err(|_| bad("frame"))?;
    if !reader.is_finished() {
        return Err(bad("end of the input"));
    }
    let frame = std::mem::take(&mut frame);
    let mut reader = frame.as_slice();
    let version = u8::decode(&mut reader).map_err(|_| bad("version"))?;
    if version != VERSION {
        return Err(format!("unsupported version: received {version}"));
    }
    let number = |reader: &mut &[u8], what| u32::decode(reader).map_err(|_| bad(what));
    let string = |reader: &mut &[u8], what| Vec::<u8>::decode(reader).map_err(|_| bad(what));
    if number(&mut reader, "type")? != SIGN {
        return Err(bad("type"));
    }
    u8::decode(&mut reader).map_err(|_| bad("log to stderr"))?;
    number(&mut reader, "log level")?;
    let key = string(&mut reader, "key")?;
    let provider = string(&mut reader, "provider")?;
    let data = string(&mut reader, "data")?;
    let algorithm = string(&mut reader, "algorithm")?;
    let compatibility = number(&mut reader, "compatibility flags")?;
    let pin = string(&mut reader, "PIN")?;
    if !reader.is_finished() {
        return Err(bad("end of the request"));
    }
    if provider != b"internal" || !algorithm.is_empty() || compatibility != 0 {
        return Err(bad("request"));
    }
    let mut key = key.as_slice();
    let read = KeypairData::decode(&mut key).map_err(|_| bad("key"))?;
    if !key.is_finished() {
        return Err(bad("end of the key"));
    }
    Ok(Request {
        key: read,
        data,
        pin: String::from_utf8(pin).map_err(|_| bad("PIN"))?,
    })
}

/// The signature as an SSH string, made as `PROTOCOL.u2f` says.
fn signature(device: &PrivateKey, request: &Request) -> Vec<u8> {
    let (algorithm, application, flags) = match &request.key {
        KeypairData::SkEd25519(sk) => (Algorithm::SkEd25519, sk.public().application(), sk.flags()),
        KeypairData::SkEcdsaSha2NistP256(sk) => (
            Algorithm::SkEcdsaSha2NistP256,
            sk.public().application(),
            sk.flags(),
        ),
        _ => panic!("not a security key's file"),
    };
    let mut trailer = vec![flags];
    trailer.extend(7u32.to_be_bytes());
    let mut signed = Sha256::digest(application).to_vec();
    signed.extend(&trailer);
    signed.extend(Sha256::digest(&request.data));
    let plain: Signature = device.try_sign(&signed).expect("the device signs");
    let mut bytes = plain.as_bytes().to_vec();
    bytes.extend(trailer);
    let blob = Signature::new(algorithm, bytes)
        .and_then(|signature| Ok(signature.encode_vec()?))
        .expect("a signature");
    let mut string = Vec::new();
    blob.encode(&mut string).expect("a string");
    string
}

fn error(code: u32) {
    answer(ERROR, &code.to_be_bytes());
}

fn answer(kind: u32, body: &[u8]) {
    let mut frame = vec![VERSION];
    frame.extend(kind.to_be_bytes());
    frame.extend(body);
    let mut framed = Vec::new();
    frame.encode(&mut framed).expect("a frame");
    write(&framed);
}

fn write(bytes: &[u8]) {
    std::io::stdout()
        .write_all(bytes)
        .expect("the answer is read");
}
