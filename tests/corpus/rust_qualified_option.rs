#![no_std]

#[repr(i32)]
pub enum Mode {
    Slow = 0,
    Fast = 1,
}

impl Mode {
    #[unsafe(no_mangle)]
    pub fn from_i32(value: i32) -> ::core::option::Option<Mode> {
        match value {
            0 => ::core::option::Option::Some(Mode::Slow),
            1 => ::core::option::Option::Some(Mode::Fast),
            _ => ::core::option::Option::None,
        }
    }

    #[unsafe(no_mangle)]
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "S" => Some(Self::Slow),
            "F" => Some(Self::Fast),
            _ => None,
        }
    }
}

#[unsafe(no_mangle)]
pub fn resolve(value: core::option::Option<Mode>) -> i32 {
    let local: ::core::option::Option<Mode> = value;
    match local {
        core::option::Option::Some(mode) => mode as i32,
        ::core::option::Option::None => 99,
    }
}
