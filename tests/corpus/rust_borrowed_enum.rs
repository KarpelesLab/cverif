#![no_std]

#[derive(Default)]
pub enum Mode {
    #[default]
    Quiet,
    Normal,
    Loud,
}

impl Mode {
    pub fn level(&self) -> u32 {
        match self {
            Mode::Quiet => 5,
            Mode::Normal => 7,
            Mode::Loud => 23,
        }
    }
}

#[unsafe(no_mangle)]
pub fn read(mode: &Mode) -> u32 {
    mode.level()
}

#[unsafe(no_mangle)]
pub fn select(mode: &mut Mode, quiet: bool) {
    *mode = if quiet { Mode::Quiet } else { Mode::Loud };
}
