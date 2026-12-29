/* The memory of an STM32F2 and the symbols of the legacy Trezor One script: the initial
   stack pointer and the stack protector's guard are one address, eight bytes below the end
   of the RAM, in no section. */
MEMORY
{
  rom (rx) : ORIGIN = 0x08000000, LENGTH = 512K
  ram (rwx) : ORIGIN = 0x20000000, LENGTH = 128K
}
ENTRY(reboot)
SECTIONS
{
  .text : { *(.text*) *(.rodata*) } >rom
  .data : { *(.data*) } >ram AT >rom
  .bss : { *(.bss*) *(COMMON) } >ram
}
_ram_start = ORIGIN(ram);
_ram_end = ORIGIN(ram) + LENGTH(ram);
_stack = _ram_end - 8;
__stack_chk_guard = _ram_end - 8;
