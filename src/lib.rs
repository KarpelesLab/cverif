//! cverif — verifies that compiled machine code faithfully matches its C or Rust source.

pub mod bindiff;
pub mod bv;
pub mod c;
pub mod cache;
pub mod certify;
pub mod ct;
pub mod detect;
pub mod discover;
pub mod explain;
pub mod fp;
pub(crate) mod fxhash;
pub mod hardfp;
pub mod image;
pub mod inputs;
mod json;
pub mod library;
pub mod lines;
pub mod mem;
pub(crate) mod ranges;
pub mod report;
pub mod rust;
pub mod sat;
pub(crate) mod stack;
pub mod sym;
pub mod term;
pub mod thumb;
pub mod timing;
pub mod verify;
pub(crate) mod workprof;

// The main types can be moved to and shared between threads: losing that is a breaking change
// for users of the library, so it is a compile error here rather than a surprise at release.
const _: () = {
    const fn send_sync<T: Send + Sync>() {}
    send_sync::<sym::Ctx>();
    send_sync::<bv::Prover>();
    send_sync::<term::Terms>();
    send_sync::<image::Image>();
    send_sync::<verify::Report>();
    send_sync::<verify::Options>();
    send_sync::<c::ast::Program>();
};
