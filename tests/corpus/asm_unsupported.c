/* Inline assembly cverif cannot give a meaning to: each function must be UNSUPPORTED with
 * the reason given in tests/asm.rs, and nothing else may be affected. */
#include <stdint.h>

uint32_t read_sp(void)
{
    uint32_t r;
    __asm volatile("mov %0, sp" : "=r"(r));
    return r;
}

/* The same in an encoding that only Thumb-2 has: the reason is what it reads. */
uint32_t read_sp_wide(void)
{
    uint32_t r;
    __asm volatile("mov.w %0, sp" : "=r"(r));
    return r;
}

/* Nothing makes the compiler keep the return address elsewhere than in LR. */
void set_lr(uint32_t v)
{
    __asm volatile("mov lr, %0" : : "r"(v));
}

/* With LR among the clobbers it does, and the write is an ordinary one (issue #253): this
 * one has a meaning. */
void set_saved_lr(uint32_t v)
{
    __asm volatile("mov lr, %0" : : "r"(v) : "lr");
}

/* With no privileged MSP entry guarantee, PSP could be the active stack. */
void set_psp(uint32_t top)
{
    __asm volatile("msr psp, %0" : : "r"(top));
}

void external_branch(void)
{
    __asm volatile("bl some_function" : : : "r0", "r1", "r2", "r3", "r12", "lr", "memory");
}

uint32_t exclusive(volatile uint32_t *p)
{
    uint32_t r;
    __asm volatile("ldrex %0, [%1]" : "=r"(r) : "r"(p) : "memory");
    return r;
}

int with_goto(int x)
{
    __asm goto("cbz %0, %l1" : : "r"(x) : : zero);
    return 1;
zero:
    return 0;
}

uint64_t wide_operand(uint64_t x)
{
    uint64_t r;
    __asm("mov %Q0, %R1\n\tmov %R0, %Q1" : "=&r"(r) : "r"(x));
    return r;
}

uint32_t peripheral(void)
{
    uint32_t r;
    __asm volatile("ldr %0, [%1]" : "=r"(r) : "r"(0x40000000u));
    return r;
}

__attribute__((naked)) uint32_t naked_with_c(uint32_t x)
{
    __asm volatile("adds r0, #1");
    return x;
}

uint32_t plain(uint32_t x)
{
    return x * 3;
}
