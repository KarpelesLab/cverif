ENTRY(_start)
SECTIONS
{
  . = 0x08000000;
  .text : { *(.text*) *(.rodata*) }
  . = 0x0a000000;
  .far : { *(.far*) }
  . = 0x20000000;
  .data : { *(.data*) }
  .bss : { *(.bss*) *(COMMON) }
}
