/* Bytes that become words: loads, call results and arguments narrower than a register. */
typedef unsigned char u8;
typedef signed char s8;
typedef unsigned int u32;

#ifndef MUTANT
#define MUTANT 0
#endif

u8 gb;
s8 gs;
struct pk { u8 a; u32 w; } __attribute__((packed)) gp;
union un { u8 b[4]; u32 w; s8 v; } gu;

extern u8 ext_b(int);
extern s8 ext_s(void);
extern _Bool ext_bool(void);
extern void ext_v(int);
/* Names the C library has, with types of the program's own. */
extern u8 labs(u8);
u8 abs(s8 x) { return x < 0 ? -x : x; }

int widen_s(const s8 *p) {
#if MUTANT == 1
    return *(const u8 *)p;
#else
    return *p;
#endif
}

u32 widen_u(const u8 *p) {
#if MUTANT == 2
    return (s8)*p;
#else
    return *p;
#endif
}

int call_s(void) {
#if MUTANT == 3
    return (u8)ext_s() + 1;
#else
    return ext_s() + 1;
#endif
}

u32 call_b(void) { return ext_b(3) * 0x01010101u; }

void pass_s(void) {
#if MUTANT == 4
    ext_v((u8)gs);
#else
    ext_v(gs);
#endif
}

/* A _Bool comes back as 0 or 1: the compiler knows the shift leaves nothing. */
int bool_shr(void) { return ext_bool() >> 1; }
int bool_word(void) { int t = ext_bool(); return t * 4; }

u32 pun(void) { gu.w = 0x11223344; gu.v = gs; return gu.w; }
u32 packed(const struct pk *p) { gp.w = p->a; return gp.w + p->w; }
u32 text(void) { char s[4] = "abc"; ext_v(s[1]); return s[0] | (u32)s[2] << 8; }

u8 use_abs(s8 x) { return abs(x) + 1; }
u8 use_labs(u8 x) { return labs(x); }
