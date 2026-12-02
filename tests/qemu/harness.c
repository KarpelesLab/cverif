/* Bare-metal harness for tests/qemu_diff.rs (see harness.S).
 *
 * Reads test cases from the host file `cases.in` through semihosting, runs each one from the
 * state it describes and writes the final registers, xPSR, fault status and every changed word
 * of the observed memory (code field and data window) to `cases.out`.
 *
 * Layout, relative to RAM_BASE:
 *   0x0000-0x0fff  code field: UDF everywhere, the case at 0x800, a `bx lr` after it,
 *                  the return pad (the address in LR) at 0xffe
 *   0x1000-0x2fff  data window, filled with a hash of the address; the stack pointer starts at
 *                  0x2000 and the word below it holds the entry address (`pop {pc}` enters)
 *   0x3000-0x3fff  harness data and stacks
 */

typedef unsigned int u32;
typedef unsigned short u16;
typedef unsigned char u8;

#define FIELD (RAM_BASE)
#define AT (RAM_BASE + 0x800)
#define WIN (RAM_BASE + 0x1000)
#define WIN_LEN 0x2000
#define SP0 (RAM_BASE + 0x2000)
#define UDF 0xdefeu
#define CODE_MAX 64
#define MEM_MAX 64
#define OUT_WORDS 24

struct case_in {
    u32 r[15];
    u32 apsr;
    u32 len;
    u8 code[CODE_MAX];
};

extern volatile u32 out_regs[OUT_WORDS];
extern void run_case(const struct case_in *c);

static int semi(int op, void *arg)
{
    register int r0 __asm__("r0") = op;
    register void *r1 __asm__("r1") = arg;
    __asm__ volatile("bkpt 0xab" : "+r"(r0) : "r"(r1) : "memory");
    return r0;
}

static int sys_open(const char *name, int len, int mode)
{
    u32 a[3] = {(u32)name, (u32)mode, (u32)len};
    return semi(0x01, a);
}

static int sys_read(int fh, void *buf, int len)
{
    u32 a[3] = {(u32)fh, (u32)buf, (u32)len};
    return len - semi(0x06, a);
}

static void sys_write(int fh, const void *buf, int len)
{
    u32 a[3] = {(u32)fh, (u32)buf, (u32)len};
    semi(0x05, a);
}

static void sys_exit(u32 code)
{
    semi(0x18, (void *)code);
    for (;;)
        ;
}

static u32 seed;

static u32 expected(u32 a)
{
    if (a < WIN)
        return UDF << 16 | UDF;
    if (a == SP0 - 4)
        return AT | 1;
    u32 x = a * 0x9e3779b1u ^ seed;
    x ^= x >> 15;
    x *= 0x85ebca77u;
    x ^= x >> 13;
    x *= 0xc2b2ae3du;
    x ^= x >> 16;
    return x;
}

static struct case_in c;
static u32 out[OUT_WORDS + 2 + 2 * MEM_MAX];
static int ofh;

void harness_main(void)
{
    static const char in_name[] = "cases.in";
    static const char out_name[] = "cases.out";
    int ifh = sys_open(in_name, sizeof in_name - 1, 1);  /* rb */
    ofh = sys_open(out_name, sizeof out_name - 1, 5);    /* wb */
    u32 hdr[4];
    if (ifh < 0 || ofh < 0 || sys_read(ifh, hdr, 16) != 16 || hdr[0] != 0x51454d55u)
        sys_exit(0x20023); /* ADP_Stopped_RunTimeErrorUnknown */
    seed = hdr[2];
    for (u32 a = FIELD; a < WIN + WIN_LEN; a += 4)
        *(volatile u32 *)a = expected(a);
    for (u32 k = 0; k < hdr[1]; k++) {
        if (sys_read(ifh, &c, sizeof c) != (int)sizeof c)
            sys_exit(0x20023);
        volatile u8 *at = (volatile u8 *)AT;
        u32 len = c.len > CODE_MAX ? CODE_MAX : c.len;
        for (u32 i = 0; i < len; i++)
            at[i] = c.code[i];
        at[len] = 0x70;
        at[len + 1] = 0x47; /* bx lr */
        __asm__ volatile("dsb\n\tisb" ::: "memory");
        run_case(&c);
        for (u32 i = 0; i < len + 2; i += 2)
            *(volatile u16 *)(AT + i) = UDF;
        u32 n = 0;
        for (u32 a = FIELD; a < WIN + WIN_LEN; a += 4) {
            u32 v = *(volatile u32 *)a, e = expected(a);
            if (v != e) {
                if (n < MEM_MAX) {
                    out[OUT_WORDS + 2 + 2 * n] = a;
                    out[OUT_WORDS + 3 + 2 * n] = v;
                }
                n++;
                *(volatile u32 *)a = e;
            }
        }
        for (int i = 0; i < OUT_WORDS; i++)
            out[2 + i] = out_regs[i];
        out[0] = n;
        out[1] = n < MEM_MAX ? n : MEM_MAX;
        /* One write per case: when a case hangs QEMU, the output names it. */
        sys_write(ofh, out, 4 * (OUT_WORDS + 2 + 2 * (int)out[1]));
    }
    sys_exit(0x20026); /* ADP_Stopped_ApplicationExit */
}
