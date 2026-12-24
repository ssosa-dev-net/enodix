#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| enodix_core::fuzzing::log_text(data));
