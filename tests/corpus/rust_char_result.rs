#![no_std]

mod errors {
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum Error {
        Invalid { c: char, index: usize },
        Empty,
        TooLong,
    }
}
use errors::Error;

#[unsafe(no_mangle)]
pub fn digit(c: u8, index: usize) -> Result<u8, Error> {
    match c {
        b'0'..=b'9' => Ok(c - b'0'),
        b'a'..=b'f' => Ok(c - b'a' + 10),
        b'A'..=b'F' => Ok(c - b'A' + 10),
        _ => Err(Error::Invalid { c: c as char, index }),
    }
}

#[unsafe(no_mangle)]
pub fn empty() -> Result<u8, Error> {
    Err(Error::Empty)
}

#[unsafe(no_mangle)]
pub fn too_long() -> Result<u8, Error> {
    Err(Error::TooLong)
}

#[unsafe(no_mangle)]
pub fn invalid(c: char, index: usize) -> Result<u8, Error> {
    Err(Error::Invalid { c, index })
}

#[unsafe(no_mangle)]
pub fn read(x: Result<u8, Error>) -> usize {
    match x {
        Ok(c) => c as usize,
        Err(e) => match e {
            Error::Empty => 42,
            Error::TooLong => 12,
            Error::Invalid { c, index } => (c as usize) ^ index,
        },
    }
}

#[unsafe(no_mangle)]
pub fn relay(x: Result<u8, Error>) -> Result<u8, Error> {
    Ok(x? ^ 7)
}

#[unsafe(no_mangle)]
pub fn failed(x: Result<u8, Error>) -> bool {
    x.is_err()
}
