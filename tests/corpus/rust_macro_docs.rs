#![no_std]

macro_rules! define {
    (#[$doc:meta] pub const $name:ident $size:literal $v:expr;) => {
        #[$doc]
        pub const $name: u32 = $v + $size;
    };
}
define! {
    /// The first constant.
    pub const COUNT 2 11;
}

#[unsafe(no_mangle)]
pub fn documented(x: u32) -> u32 {
    x ^ COUNT
}

macro_rules! choose {
    (#[doc = " selected"]) => { 1u32 };
    (#[doc = r#" selected"#]) => { 7u32 };
    (#[doc = r" selected"]) => { 2u32 };
    (#[doc = r##" one "# two "##]) => { 3u32 };
    (#![doc = $msg:literal]) => { 4u32 };
    (#[$attr:meta]) => { 5u32 };
    () => { 6u32 };
}

macro_rules! nested {
    ($bang:tt) => {
        choose $bang {
            /// selected
        }
    };
}

// A comment in a matcher does not require an attribute in the input.
macro_rules! make {
    () => {
        macro_rules! inside {
            (call!(/** ignored */)) => { 1u32 };
            (call!(#[doc = r" ignored "])) => { 2u32 };
        }
    };
}
make!();

#[unsafe(no_mangle)]
pub fn chosen(x: u32) -> u32 {
    x ^ (nested!(!)
        | choose! { /** one "# two */ } << 3
        | choose! { /*! inner */ } << 6
        | choose! {
            //! inner
        } << 9
        | choose! { /** normal /* nested */ text */ } << 12
        | choose! { /**/ /*** ordinary */
            //// ordinary
        } << 15
        | inside!(call!(/** ignored */)) << 18
        | inside!(call!()) << 21)
}

macro_rules! length {
    (#[doc = $msg:literal]) => { $msg.len() as u32 };
}

#[unsafe(no_mangle)]
pub fn doc_len(x: u32) -> u32 {
    x ^ length! {
        /// raw \n text
    }
}
