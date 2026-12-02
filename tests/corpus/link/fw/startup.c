#include "board.h"

/* Provided by the linker script. */
extern uint32_t _sidata, _sdata, _edata, _sbss, _ebss, _estack;

void Reset_Handler(void) {
    uint32_t *src = &_sidata;
    uint32_t *dst = &_sdata;
    while (dst < &_edata)
        *dst++ = *src++;
    for (dst = &_sbss; dst < &_ebss; dst++)
        *dst = 0;
    main();
    for (;;) {
    }
}

void Default_Handler(void) {
    for (;;) {
    }
}

void SysTick_Handler(void) { g_ticks++; }

void UART_Handler(void) {
    uint32_t c = UART_DR;
    ring_push(&g_rx, (uint8_t)c);
}

__attribute__((section(".vectors"), used)) void (*const g_vectors[])(void) = {
    (void (*)(void))&_estack,
    Reset_Handler,
    Default_Handler, /* NMI */
    Default_Handler, /* HardFault */
#if MUTANT == 2
    UART_Handler,
    SysTick_Handler,
#else
    SysTick_Handler,
    UART_Handler,
#endif
};
