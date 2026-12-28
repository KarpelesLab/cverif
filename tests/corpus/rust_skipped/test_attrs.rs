#![no_std]

// Without `test` these two say nothing: the function is compiled as written.
#[should_panic(expected = "never")]
#[ignore = "not a test"]
#[unsafe(no_mangle)]
pub extern "C" fn kept(x: u32) -> u32 {
    x ^ 0x3c
}

#[test]
#[should_panic]
fn overflow() {
    loop {}
}

#[test]
#[ignore]
fn slow() {}
