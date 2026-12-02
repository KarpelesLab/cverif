/* Inline assembly as Cortex-M firmware uses it: CMSIS intrinsics, critical sections,
 * barriers, a supervisor call, a naked fault handler, and computational asm that could
 * have been written in C (cverif reports it).  Builds for every Cortex-M (Thumb-1 too).
 *
 * -DMUTANT=n builds a binary that differs from this source in one function (see
 * tests/asm.rs): the binary is compared against the unmutated source. */
#include "asm_cmsis.h"

#ifndef MUTANT
#define MUTANT 0
#endif

#define SCB_VTOR (*(volatile uint32_t *)0xE000ED08u)
#define SCB_ICSR (*(volatile uint32_t *)0xE000ED04u)

volatile uint32_t ticks;
uint32_t shared_count;
uint32_t shared_sum;
volatile uint32_t ready;

/* Critical section with interrupts masked. */
void crit_increment(void)
{
#if MUTANT == 2
    __disable_irq();
    __enable_irq();
    shared_count++;
#else
    __disable_irq();
    shared_count++;
#if MUTANT != 1
    __enable_irq();
#endif
#endif
}

/* Nested critical section: PRIMASK is saved and restored. */
uint32_t crit_add(uint32_t x)
{
    uint32_t primask = __get_PRIMASK();
    __disable_irq();
    shared_sum += x;
    ticks = shared_sum;
#if MUTANT == 3
    __set_PRIMASK(0);
#else
    __set_PRIMASK(primask);
#endif
    return primask;
}

/* Relocate the vector table: the write must complete before the barrier. */
void set_vector_table(uint32_t base)
{
    SCB_VTOR = base;
#if MUTANT == 4
    __DMB();
#else
    __DSB();
#endif
    __ISB();
}

void pend_switch(void)
{
    SCB_ICSR = 1u << 28;
#if MUTANT == 5
    __ISB();
    __DSB();
#else
    __DSB();
    __ISB();
#endif
}

/* Sleep until an interrupt unless there is work. */
void idle(void)
{
    if (!ready)
        __WFI();
    __NOP();
}

void signal_event(void)
{
    ready = 1;
    __SEV();
}

/* Supervisor call: arguments and result in fixed registers. */
int svc_add(int a, int b)
{
    register int r0 __asm("r0") = a;
    register int r1 __asm("r1") = b;
#if MUTANT == 6
    __asm volatile("svc #2" : "+r"(r0) : "r"(r1) : "memory");
#else
    __asm volatile("svc #1" : "+r"(r0) : "r"(r1) : "memory");
#endif
    return r0;
}

uint32_t in_handler(void)
{
    return __get_IPSR() != 0;
}

uint32_t stack_info(uint32_t which)
{
    if (which)
        return __get_PSP();
    return __get_MSP();
}

/* A compiler barrier orders nothing at run time. */
uint32_t barrier_only(uint32_t *p)
{
    *p = 1;
    __COMPILER_BARRIER();
    return *p + 1;
}

/* Computational asm: all of these could be C. */
uint32_t swap16(uint32_t x)
{
#if MUTANT == 7
    return __REV(x);
#else
    return __REV16(x);
#endif
}

uint32_t add_carry(uint32_t a, uint32_t b)
{
    uint32_t r;
    __asm(".syntax unified\n\tadds %0, %1, %2" : "=l"(r) : "l"(a), "l"(b) : "cc");
    return r;
}

uint32_t load_word(const uint32_t *p)
{
    uint32_t r;
    __asm volatile("ldr %0, %1" : "=l"(r) : "m"(*p));
    return r;
}

uint32_t shift_mix(uint32_t x)
{
    uint32_t t;
    __asm(".syntax unified\n\t"
          "lsls %[t], %[x], #3\n\t"
          "eors %[t], %[x]"
          : [t] "=&l"(t)
          : [x] "l"(x)
          : "cc");
    return t;
}

/* The fault handler gets the stack frame of whichever stack was in use. */
void hard_fault_c(uint32_t *frame);

__attribute__((naked)) void HardFault_Handler(void)
{
    __asm volatile(
        "  movs r0, #4\n"
        "  mov r1, lr\n"
        "  tst r0, r1\n"
        "  beq 1f\n"
#if MUTANT == 8
        "  mrs r0, msp\n"
#else
        "  mrs r0, psp\n"
#endif
        "  ldr r1, =hard_fault_c\n"
        "  bx r1\n"
        "1:\n"
        "  mrs r0, msp\n"
        "  ldr r1, =hard_fault_c\n"
        "  bx r1\n");
}

/* Builtins instead of asm: what the lint suggests. */
uint32_t bswap(uint32_t x)
{
    return __builtin_bswap32(x);
}

uint16_t bswap16(uint16_t x)
{
    return __builtin_bswap16(x);
}

int leading_zeros(uint32_t x)
{
    return x ? __builtin_clz(x) : 32;
}

int trailing_zeros(uint32_t x)
{
    return x ? __builtin_ctz(x) : 32;
}

int bits_set(uint32_t x)
{
    return __builtin_popcount(x);
}

uint32_t clz_cmsis(uint32_t x)
{
    return __CLZ(x);
}

/* Fences: dmb ish, ordered with memory. */
void publish(uint32_t *slot, uint32_t v)
{
    *slot = v;
#if MUTANT == 9
    __atomic_signal_fence(__ATOMIC_SEQ_CST);
#else
    __sync_synchronize();
#endif
    ready = 1;
}

uint32_t consume(const uint32_t *slot)
{
    while (!ready)
        ;
    __atomic_thread_fence(__ATOMIC_ACQUIRE);
    return *slot;
}
