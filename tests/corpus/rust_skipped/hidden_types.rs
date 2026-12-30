#![no_std]

#[repr(transparent)]
pub struct Word(pub u32);

// Neither hidden type is the module's Marker.
#[repr(transparent)]
pub struct Marker(pub u32);

pub trait Start {
    type Result;
}
pub trait End {
    type Result;
}

const _: () = {
    pub struct Marker;
    impl<T> core::ops::Add<T> for Marker {
        type Output = T;
        fn add(self, rhs: T) -> T {
            rhs
        }
    }
    impl Start for Word {
        type Result = Marker;
    }
};

const _: () = {
    pub struct Marker;
    impl End for Word {
        type Result = Marker;
    }
};

type Hidden = <Word as Start>::Result;

#[unsafe(no_mangle)]
pub extern "C" fn outer_size() -> u32 {
    core::mem::size_of::<Marker>() as u32
}

#[unsafe(no_mangle)]
pub extern "C" fn hidden_size() -> u32 {
    core::mem::size_of::<Hidden>() as u32
}
