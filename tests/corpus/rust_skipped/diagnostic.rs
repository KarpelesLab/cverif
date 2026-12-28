#![no_std]

#[diagnostic::on_unimplemented(message = "`{Self}` has no size", label = "here")]
pub trait Size {
    fn size(&self) -> u32;
}

pub struct Word(pub u32);

#[diagnostic::do_not_recommend]
impl Size for Word {
    fn size(&self) -> u32 {
        self.0.count_ones()
    }
}

#[diagnostic::no_such_hint]
#[unsafe(no_mangle)]
pub extern "C" fn stepped(x: u32) -> u32 {
    x.wrapping_add(7)
}
