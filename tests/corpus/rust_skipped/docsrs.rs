//! A crate that asks for rustdoc's `doc_cfg` when it is documented. The
//! gate lets `#[doc(cfg(...))]` be written and changes nothing that is
//! compiled: the crate reads the same whether `docsrs` is set or not.
#![no_std]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![allow(unexpected_cfgs)]

#[cfg_attr(docsrs, doc(cfg(feature = "wide")))]
#[unsafe(no_mangle)]
pub fn tripled(x: u32) -> u32 {
    x.wrapping_mul(3)
}
