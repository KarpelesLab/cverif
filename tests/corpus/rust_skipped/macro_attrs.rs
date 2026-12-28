#![no_std]

macro_rules! steps {
    ($($name:ident: $n:literal),* $(,)?) => {
        $(
            #[unsafe(no_mangle)]
            pub extern "C" fn $name(x: u32) -> u32 {
                x.wrapping_add($n)
            }
        )*
    };
}

// An attribute of an invocation says nothing of the items that come out.
#[rustfmt::skip]
steps! {
    by_three: 3, by_five: 5,
}

#[doc = "Nothing is documented here."]
#[allow(dead_code)]
steps!(by_seven: 7);

macro_rules! method {
    ($name:ident, $n:literal) => {
        pub fn $name(&self) -> u32 {
            self.value.rotate_left($n)
        }
    };
}

#[repr(C)]
pub struct Counter {
    pub value: u32,
}

impl Counter {
    #[rustfmt::skip]
    method! { turned, 9 }
}

#[unsafe(no_mangle)]
pub extern "C" fn turned(counter: &Counter) -> u32 {
    counter.turned()
}
