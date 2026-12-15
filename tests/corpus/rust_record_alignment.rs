#![no_std]

#[repr(C, packed)]
pub struct Tag {
    pub kind: u8,
    pub word: u32,
}

#[repr(packed(2), C)]
pub struct Frame {
    pub prefix: u8,
    pub count: u32,
    pub tail: u8,
}

#[repr(C)]
#[repr(align(16))]
pub struct Slot {
    pub ready: u8,
    pub data: u32,
}

#[repr(C)]
pub struct Batch {
    pub kind: u8,
    pub slot: Slot,
    pub next: u32,
}

#[unsafe(no_mangle)]
pub fn read_tag(tag: &Tag) -> u32 {
    tag.word
}

#[unsafe(no_mangle)]
pub fn write_count(frame: &mut Frame, value: u32) {
    frame.count = value;
}

#[unsafe(no_mangle)]
pub fn read_batch(batch: &Batch) -> u32 {
    batch.slot.data ^ batch.next
}

#[unsafe(no_mangle)]
pub fn layout() -> usize {
    size_of::<Tag>() + size_of::<Frame>() + size_of::<Batch>()
        + align_of::<Frame>() + align_of::<Slot>() + core::mem::offset_of!(Batch, slot.data)
}
