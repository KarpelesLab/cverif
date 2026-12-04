/* A firmware that defines the stack protector's guard and failure handler itself, as
 * Trezor One's legacy/setup.c does: the guard is a plain global set at boot, and
 * __stack_chk_fail is a noreturn function of the program. */
#include <stdint.h>

uint32_t __stack_chk_guard;

extern void layoutDialog(const char *line1, const char *line2);
extern void __attribute__((noreturn)) shutdown(void);
extern uint32_t random32(void);
extern int ext(int);
extern void fill(char *p, int n);

static inline void __attribute__((noreturn)) fault_handler(const char *line1)
{
    layoutDialog(line1, "detected.");
    shutdown();
}

void __attribute__((noreturn)) __stack_chk_fail(void)
{
    fault_handler("Stack smashing");
}

void hard_fault_handler(void)
{
    fault_handler("Hard fault");
}

/* Changes the guard and returns: its own canary check fails. */
void reseed(void)
{
    __stack_chk_guard = random32();
}

typedef struct {
    uint32_t val[3];
} bignum;

void bn_one(bignum *a)
{
    a->val[0] = 1;
    a->val[1] = 0;
#if MUTANT == 1
    a->val[2] = 1;
#else
    a->val[2] = 0;
#endif
}

void data2hex(const uint8_t *data, char *str)
{
    const char hexdig[] = "0123456789abcdef";
    str[0] = hexdig[(data[0] >> 4) & 0xF];
    str[1] = hexdig[data[0] & 0xF];
    str[2] = 0;
}

int buffer(int x)
{
    char buf[16];
    buf[0] = (char)x;
    fill(buf, 16);
    return buf[1] + x;
}

int stored_then_called(int *out, int x)
{
    *out = x;
#if MUTANT == 2
    return ext(x + 1);
#else
    return ext(x);
#endif
}
