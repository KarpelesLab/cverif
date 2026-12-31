#![no_std]

pub enum Fault {
    Bad(char, usize),
    Empty,
    Long,
}

#[unsafe(no_mangle)]
pub fn success() -> Result<(), Fault> {
    Ok(())
}

#[unsafe(no_mangle)]
pub fn fail(long: bool) -> Result<(), Fault> {
    if long { Err(Fault::Long) } else { Err(Fault::Empty) }
}

#[unsafe(no_mangle)]
pub fn invalid(c: char, i: usize) -> Result<(), Fault> {
    Err(Fault::Bad(c, i))
}

#[unsafe(no_mangle)]
pub fn inspect(x: Result<(), Fault>) -> usize {
    match x {
        Ok(()) => 3,
        Err(fault) => match fault {
            Fault::Bad(c, i) => (c as usize) ^ i,
            Fault::Empty => 1,
            Fault::Long => 2,
        },
    }
}

#[unsafe(no_mangle)]
pub fn failed(x: Result<(), Fault>) -> bool {
    x.is_err()
}
