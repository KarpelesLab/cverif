/* Flash at 0x08000000, RAM at 0x20000000; initialised data is stored in flash after the
 * code and copied to RAM by Reset_Handler. */
MEMORY
{
    FLASH (rx)  : ORIGIN = 0x08000000, LENGTH = 64K
    RAM   (rwx) : ORIGIN = 0x20000000, LENGTH = 8K
}
ENTRY(Reset_Handler)
/* Entry points that nothing in the image calls: keep them through --gc-sections. */
EXTERN(str_ready str_tail str_full str_pick str_entry str_value str_banner str_say ring_pushed)
SECTIONS
{
    .vectors : { KEEP(*(.vectors)) } > FLASH
    .text : { *(.text*) } > FLASH
    /* g_banner goes first: its bytes then precede the identical string literal. */
    .rodata : { *(.rodata.g_banner) *(.rodata*) . = ALIGN(4); } > FLASH
    _sidata = LOADADDR(.data);
    .data : { _sdata = .; *(.data*) . = ALIGN(4); _edata = .; } > RAM AT > FLASH
    .bss (NOLOAD) : { _sbss = .; *(.bss*) *(COMMON) . = ALIGN(4); _ebss = .; } > RAM
    _estack = ORIGIN(RAM) + LENGTH(RAM);
    .ARM.attributes 0 : { *(.ARM.attributes) }
    /DISCARD/ : { *(.ARM.exidx*) *(.note*) }
}
