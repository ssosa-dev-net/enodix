//! ZMODEM driven by a fuzzer's script ([`crate::fuzzing`]): frames with
//! right CRCs, which a fuzzer does not find by itself, among raw bytes.

use super::super::fuzzed::Driven;
use super::super::ModemProtocol;
use super::*;
use crate::fuzzing::Script;

pub(crate) fn zmodem(data: &[u8], folder: &Path) {
    let mut script = Script::new(data);
    let how = script.byte();
    let (receive, resume) = (how & 1 == 0, how & 2 != 0);
    let mut driven = Driven::start(ModemProtocol::Zmodem, receive, resume, folder);
    let mut watch = OfferWatch::default();
    while !script.done() && !driven.ended() {
        let bytes = match script.byte() % 8 {
            0 => {
                driven.wait(&mut script);
                continue;
            }
            1 => {
                driven.answer(&mut script);
                continue;
            }
            2..=3 => {
                let how = script.byte();
                let header = Header {
                    kind: script.byte(),
                    data: script.number().to_le_bytes(),
                };
                match how % 3 {
                    0 => hex_header(header),
                    1 => binary_header(header, Crc::Sixteen, &mut escaper(how)),
                    _ => binary_header(header, Crc::ThirtyTwo, &mut escaper(how)),
                }
            }
            4..=5 => {
                let how = script.byte();
                let crc = if how & 1 == 0 {
                    Crc::Sixteen
                } else {
                    Crc::ThirtyTwo
                };
                let end = [ZCRCE, ZCRCG, ZCRCQ, ZCRCW][usize::from(how >> 1 & 0x03)];
                subpacket(&script.chunk(), end, crc, &mut escaper(how))
            }
            _ => script.chunk().into_owned(),
        };
        // The same bytes in a session's output, outside a transfer.
        let _ = watch.output(&bytes, Instant::now());
        assert!(
            watch.digits.len() < 14,
            "{} digits held",
            watch.digits.len()
        );
        driven.device_sends(&bytes);
    }
    driven.finish();
}

fn escaper(how: u8) -> Escaper {
    Escaper {
        controls: how & 0x80 != 0,
        last: 0,
    }
}
