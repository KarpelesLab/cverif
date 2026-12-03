/* Inline assembly: M-profile system instructions as observable events, functions written in
 * assembly, and callers of a routine that may return twice. */

typedef unsigned int u32;
typedef unsigned char u8;

u32 g_ticks;
u32 g_shared;
volatile u32 g_flag;
extern void ext_work(u32 x);
extern u32 ext_get(void);

/* --- small equivalents of the usual core-access helpers ----------------------------- */

static inline __attribute__((always_inline)) void irq_disable(void) {
    __asm volatile("cpsid i" : : : "memory");
}

static inline __attribute__((always_inline)) void irq_enable(void) {
    __asm volatile("cpsie i" : : : "memory");
}

static inline __attribute__((always_inline)) u32 primask_get(void) {
    u32 result;
    __asm volatile("mrs %0, primask" : "=r"(result));
    return result;
}

static inline __attribute__((always_inline)) void primask_set(u32 v) {
    __asm volatile("msr primask, %0" : : "r"(v) : "memory");
}

static inline __attribute__((always_inline)) void wait_for_interrupt(void) {
    __asm volatile("wfi");
}

/* --- events -------------------------------------------------------------------------- */

void as_disable(void) {
#if MUTANT != 8
    irq_disable();
#endif
}

void as_enable(void) {
    irq_enable();
}

void as_nop(void) {
    __asm volatile("nop");
}

void as_wfi(void) {
    wait_for_interrupt();
#if MUTANT == 7
    wait_for_interrupt();
#endif
}

void as_wfe_sev(void) {
#if MUTANT == 9
    __asm volatile("wfe\n\tsev\n\twfe");
#else
    __asm volatile("sev\n\twfe\n\twfe");
#endif
}

void as_bkpt(void) {
#if MUTANT == 4
    __asm__("bkpt #4");
#else
    __asm__("bkpt #3");
#endif
}

void as_barriers(void) {
#if MUTANT == 10
    __asm volatile("dmb");
#else
    __asm volatile("dsb");
#endif
    __asm volatile("isb");
}

u32 as_primask(void) {
    return primask_get();
}

/* A critical section: the store happens between the two events. */
void as_critical(u32 v) {
#if MUTANT == 1
    irq_disable();
    irq_enable();
    g_shared = v;
#elif MUTANT == 2
    irq_enable();
    g_shared = v;
    irq_disable();
#else
    irq_disable();
    g_shared = v;
    irq_enable();
#endif
}

/* Save the interrupt state, mask, work, restore. */
void as_save_restore(u32 v) {
    u32 saved = primask_get();
    irq_disable();
    g_shared += v;
#if MUTANT == 3
    primask_set(saved ^ 1);
#else
    primask_set(saved);
#endif
}

u32 as_inc_atomic(void) {
    u32 saved = primask_get();
#if MUTANT != 11
    irq_disable();
#endif
    u32 n = ++g_ticks;
    primask_set(saved);
    return n;
}

/* Events ordered with calls and with volatile accesses. */
void as_around_call(u32 x) {
    irq_disable();
#if MUTANT == 6
    irq_enable();
    ext_work(x);
#else
    ext_work(x);
    irq_enable();
#endif
    ext_work(x + 1);
}

void as_wait_flag(void) {
    g_flag = 1;
    wait_for_interrupt();
    g_flag = 0;
}

u32 as_cond(u32 x) {
    if (x & 1) {
#if MUTANT == 12
        __asm volatile("cpsid f" : : : "memory");
#else
        irq_disable();
#endif
        g_shared = x;
        irq_enable();
        return 1;
    }
    return 0;
}

void as_set_primask(u32 v) {
#if MUTANT == 13
    primask_set(v & 3);
#else
    primask_set(v & 1);
#endif
}

u32 as_svc(u32 x) {
#if MUTANT == 5
    __asm volatile("svc 6");
#else
    __asm volatile("svc 5");
#endif
    return x + 1;
}

/* --- functions written in assembly --------------------------------------------------- */

/* Only assembly, and not instructions that have a meaning here (the stack pointer). */
__attribute__((noinline)) void as_raw(void) {
    __asm volatile("mov r3, sp\n"
                   "mov r2, r3\n" : : : "r2", "r3");
}

__attribute__((naked, noinline)) u32 as_naked(u32 a) {
    __asm volatile("mov r1, r0\n"
                   "bx lr\n");
}

/* Their callers see ordinary external functions. */
u32 as_call_raw(u32 a) {
    as_raw();
    return a + 1;
}

u32 as_call_naked(u32 a) {
    return as_naked(a ^ 5);
}

/* --- a routine that may return twice ------------------------------------------------- */

typedef struct jb {
    u32 regs[10];
    u32 ret;
} jb_t;

extern u32 my_push(jb_t *b) __attribute__((returns_twice));
extern void my_pop(void);
extern void my_fail(jb_t *b);

/* The handler uses only the buffer, which the routine fills in. */
u32 as_try(u32 x) {
    jb_t b;
    if (my_push(&b) == 0) {
        ext_work(x);
#if MUTANT != 14
        my_pop();
#endif
        return 0;
    }
    return b.ret;
}

/* A value computed before the call and used on both returns. */
u32 as_try_keep(u32 x) {
    jb_t b;
    u32 y = x * 3 + 1;
    if (my_push(&b) == 0) {
        ext_work(y);
        my_pop();
        return y;
    }
#if MUTANT == 15
    return x + b.ret;
#else
    return y + b.ret;
#endif
}

/* The handler calls out as well. */
u32 as_try_cleanup(u32 x) {
    jb_t b;
    if (my_push(&b) == 0) {
        ext_work(x);
        ext_work(x + 1);
        my_pop();
        return 1;
    }
    ext_work(b.ret);
    return 0;
}

/* A volatile local updated before the jump and read after it: defined behaviour in C, and
 * its slot in the frame changes between the two returns: proved only where the binary's slot
 * holds the local at every call that may jump back. */
u32 as_try_volatile(u32 x) {
    jb_t b;
    volatile u32 stage = 0;
    if (my_push(&b) == 0) {
        stage = 1;
        ext_work(x);
        stage = 2;
        ext_work(x + 1);
        my_pop();
        return 0;
    }
    return stage;
}
