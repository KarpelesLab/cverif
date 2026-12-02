/* Inline assembly that needs ARMv7-M (Cortex-M3/M4): BASEPRI masking, fault masking,
 * saturation and bit reversal intrinsics, and a PendSV context switch in the style of the
 * FreeRTOS Cortex-M3 port.  -DMUTANT=n: see tests/asm.rs. */
#include "asm_cmsis.h"

#ifndef MUTANT
#define MUTANT 0
#endif

#define MAX_SYSCALL_PRIORITY 0xbf

uint32_t task_counter;

/* Mask interrupts up to a priority, as an RTOS kernel does. */
uint32_t raise_basepri(void)
{
    uint32_t old = __get_BASEPRI();
#if MUTANT == 1
    __set_BASEPRI(MAX_SYSCALL_PRIORITY);
#else
    __set_BASEPRI_MAX(MAX_SYSCALL_PRIORITY);
#endif
    __DSB();
    __ISB();
    return old;
}

void restore_basepri(uint32_t old)
{
    __set_BASEPRI(old);
}

void kernel_tick(void)
{
    uint32_t old = __get_BASEPRI();
    __set_BASEPRI(MAX_SYSCALL_PRIORITY);
    __ISB();
    task_counter++;
#if MUTANT == 2
    __set_BASEPRI(0);
#else
    __set_BASEPRI(old);
#endif
}

void fault_section(uint32_t *p)
{
    __disable_fault_irq();
    *p = 0;
    __enable_fault_irq();
}

uint32_t faultmask_state(void)
{
    return __get_FAULTMASK();
}

int32_t clamp_q7(int32_t x)
{
    return __SSAT(x, 8);
}

uint32_t clamp_u10(int32_t x)
{
#if MUTANT == 3
    return __USAT(x, 9);
#else
    return __USAT(x, 10);
#endif
}

uint32_t reverse_bits(uint32_t x)
{
    return __RBIT(x);
}

uint32_t field(uint32_t x)
{
    uint32_t r;
    __asm("ubfx %0, %1, #4, #8" : "=r"(r) : "r"(x));
    return r;
}

/* Context switch: save r4-r11 of the outgoing task on its process stack, ask the kernel for
 * the next task, restore its registers and return into it. */
void switch_context(void);
extern void *volatile current_tcb;

__attribute__((naked)) void PendSV_Handler(void)
{
    __asm volatile(
        "  mrs r0, psp\n"
        "  isb\n"
        "  ldr r3, current_tcb_const\n"
        "  ldr r2, [r3]\n"
#if MUTANT == 4
        "  stmdb r0!, {r4-r10}\n"
#else
        "  stmdb r0!, {r4-r11}\n"
#endif
        "  str r0, [r2]\n"
        "  stmdb sp!, {r3, r14}\n"
        "  mov r0, %0\n"
        "  msr basepri, r0\n"
        "  dsb\n"
        "  isb\n"
        "  bl switch_context\n"
        "  mov r0, #0\n"
        "  msr basepri, r0\n"
        "  ldmia sp!, {r3, r14}\n"
        "  ldr r1, [r3]\n"
        "  ldr r0, [r1]\n"
        "  ldmia r0!, {r4-r11}\n"
        "  msr psp, r0\n"
        "  isb\n"
        "  bx r14\n"
        "  .align 4\n"
        "current_tcb_const: .word current_tcb\n" ::"i"(MAX_SYSCALL_PRIORITY));
}

/* Start the first task: switch to the process stack and branch to it. */
__attribute__((naked)) void start_first_task(void)
{
    __asm volatile(
        "  ldr r0, =0xE000ED08\n"
        "  ldr r0, [r0]\n"
        "  ldr r0, [r0]\n"
        "  msr msp, r0\n"
        "  cpsie i\n"
        "  cpsie f\n"
        "  dsb\n"
        "  isb\n"
#if MUTANT == 5
        "  svc 1\n"
#else
        "  svc 0\n"
#endif
        "  nop\n"
        "  .ltorg\n");
}
