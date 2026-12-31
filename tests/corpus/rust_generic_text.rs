#![no_std]

#[inline(always)]
fn bytes<T: AsRef<[u8]>>(text: T) -> usize {
    text.as_ref().len()
}

#[inline(always)]
fn second<T: AsRef<[u8]>>(text: T) -> u8 {
    text.as_ref()[1]
}

#[unsafe(no_mangle)]
pub fn shared(text: &str) -> usize {
    bytes(text)
}

#[unsafe(no_mangle)]
pub fn exclusive(text: &mut str) -> usize {
    bytes(text)
}

#[unsafe(no_mangle)]
pub fn direct() -> u8 {
    second("λ")
}

#[unsafe(no_mangle)]
pub fn via_local() -> u8 {
    let value = b"a\0b";
    second(value)
}

#[unsafe(no_mangle)]
pub fn via_constant() -> usize {
    const LABEL: &str = "λ";
    let label = LABEL;
    bytes(label)
}
