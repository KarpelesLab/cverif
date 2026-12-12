/* An application of a CMSIS 3 style core header (core_sc.h), included as an SDK's os.h does:
 * the device facts defined first, then the header.  Built with -D__IO=volatile as well.
 * Each `-DMUTANT=n` build changes the binary of the functions tests/asm.rs names. */
#include "stddef.h"
#define __MPU_PRESENT 1
#define __CHECK_DEVICE_DEFINES
#include <core_sc.h>
#include "stdint.h"

volatile uint32_t shared;

uint32_t irq_save(void) {
    uint32_t pm = __get_PRIMASK();
    __disable_irq();
    return pm;
}

void irq_restore(uint32_t pm) { __set_PRIMASK(pm); }

void irq_on(void) { __enable_irq(); }

void crit_inc(void) {
    uint32_t pm = __get_PRIMASK();
    __disable_irq();
#if MUTANT == 7
    __set_PRIMASK(pm);
    shared++;
#else
    shared++;
    __set_PRIMASK(pm);
#endif
}

void nvic_enable(uint32_t irqn) {
#if MUTANT == 5
    NVIC->ICER[0] = (1u << (irqn & 0x1Fu));
#else
    NVIC->ISER[0] = (1u << (irqn & 0x1Fu));
#endif
}

void nvic_prio(uint32_t irqn, uint32_t prio) {
    uint32_t sh = (irqn & 3u) * 8u;
    NVIC->IP[irqn >> 2] = (NVIC->IP[irqn >> 2] & ~(0xFFu << sh)) |
                          (((prio << (8 - __NVIC_PRIO_BITS)) & 0xFFu) << sh);
}

uint32_t tick_setup(uint32_t t) { return SysTick_Config(t); }

uint32_t partno(void) { return (SCB->CPUID & SCB_CPUID_PARTNO_Msk) >> SCB_CPUID_PARTNO_Pos; }

uint32_t vtor(void) { return SCB->VTOR & SCB_VTOR_TBLOFF_Msk; }

void sfcr_key(uint32_t key) { SCB->SFCR = key << SCB_SFCR_SECKEY_Pos; }

uint32_t actlr(void) { return SCnSCB->ACTLR; }

uint32_t pending(void) {
    return (SCB->ICSR & SCB_ICSR_VECTPENDING_Msk) >> SCB_ICSR_VECTPENDING_Pos;
}

void pendsv(void) { SCB->ICSR = SCB_ICSR_PENDSVSET_Msk; }

uint32_t calib(void) { return SysTick->CALIB & SysTick_CALIB_TENMS_Msk; }

void mpu_region(uint32_t n, uint32_t base, uint32_t attr) {
    MPU->RNR = n;
    MPU->RBAR = base & MPU_RBAR_ADDR_Msk;
    MPU->RASR = attr | MPU_RASR_ENABLE_Msk;
    __DSB();
    __ISB();
}

uint32_t mpu_regions(void) { return (MPU->TYPE & MPU_TYPE_DREGION_Msk) >> MPU_TYPE_DREGION_Pos; }

uint32_t isr_number(void) {
    IPSR_Type i;
    i.w = __get_IPSR();
    return i.b.ISR;
}

uint32_t spsel(void) {
    CONTROL_Type c;
    c.w = __get_CONTROL();
#if MUTANT == 9
    return c.b.nPRIV;
#else
    return c.b.SPSEL;
#endif
}

void control_bits(CONTROL_Type *c) {
    c->b.nPRIV = 1;
    c->b.SPSEL = 0;
}

uint32_t swap32(uint32_t v) { return __REV(v); }

uint32_t swap16(uint32_t v) { return __REV16(v); }

int32_t swap16s(int32_t v) { return __REVSH(v); }

uint32_t psp(void) { return __get_PSP(); }

void idle(void) {
    __NOP();
    __WFI();
    __SEV();
    __WFE();
    __DMB();
}

void reset(void) { NVIC_SystemReset(); }

uint32_t version(void) { return __SC_CMSIS_VERSION + __CORTEX_SC + __FPU_USED; }

/* Not given a meaning: the flags the compiler's code left, a stack switch. */
uint32_t flags(void) {
    APSR_Type a;
    a.w = __get_APSR();
    return a.b.N | (a.b.Z << 1);
}

void set_msp(uint32_t v) { __set_MSP(v); }
