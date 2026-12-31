#![no_std]

#[repr(C)]
pub struct Item<T>(pub T);

impl Item<u32> {
    #[inline(always)]
    pub fn read(&self) -> u32 { self.0 ^ 7 }
}

impl<T: Copy> Item<T> {
    #[inline(always)]
    pub fn load(&self) -> T { self.0 }
}

// Explicit linker names for compatibility with an earlier build.
#[unsafe(export_name = "_ZN19rust_legacy_exports15Item$LT$u32$GT$4read17h8a15169957b323ccE")]
#[inline(never)]
pub fn old_read(p: &Item<u32>) -> u32 { p.0 ^ 19 }

#[unsafe(export_name = "_ZN19rust_legacy_exports13Item$LT$T$GT$4load17ha892c9b57a149a7cE")]
#[inline(never)]
pub fn old_load(p: &Item<u32>) -> u32 { p.0 ^ 31 }

#[unsafe(no_mangle)]
pub fn combine(p: &Item<u32>) -> u32 {
    old_read(p) ^ old_load(p) ^ p.read().wrapping_add(p.load())
}
