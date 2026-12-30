// claim: LOCK-6
// claim: LOCK-8
#![no_main]
include!("../src/shim.rs");
libfuzzer_sys::fuzz_target!(|input: &[u8]| gripsack_fuzz::dispatch(
    &gripsack_fuzz::Authority::acquire(),
    "lock",
    input
));
