//! cverif — verifies that compiled machine code faithfully matches its C source.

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
pub mod library;
pub mod lines;
pub(crate) mod ranges;
pub mod report;
pub mod sat;
pub mod sym;
pub mod term;
pub mod thumb;
pub mod timing;
pub mod verify;
pub(crate) mod workprof;
