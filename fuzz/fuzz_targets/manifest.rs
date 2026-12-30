// claim: MAN-7
#![no_main]
include!("../src/shim.rs");
libfuzzer_sys::fuzz_target!(|input: &[u8]| gripsack_fuzz::dispatch(
    &gripsack_fuzz::Authority::acquire(),
    "manifest",
    input
));
