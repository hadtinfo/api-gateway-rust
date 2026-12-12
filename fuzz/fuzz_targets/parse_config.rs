#![no_main]
use libfuzzer_sys::fuzz_target;
fuzz_target!(|data: &[u8]| {
    if let Ok(s) = std::str::from_utf8(data) {
        if let Ok(c) = gateway_config::parse(s) { let _ = gateway_config::compile(&c); }
    }
});
