/* Declarations that drifted from the definitions in defs.c: each side was compiled for its
   own, and the calling convention says what happens. */
#ifndef MUTANT
#define MUTANT 0
#endif

extern int get(void);                /* unsigned char get(void) */
extern int inc(int);                 /* unsigned char inc(unsigned char) */
extern int sget(void);               /* signed char sget(void) */
extern unsigned bget(void);          /* _Bool bget(void) */
extern unsigned char wide(void);     /* int wide(void) */
extern unsigned short hget(void);    /* short hget(void) */
extern int g_as_int;                 /* unsigned char */
extern signed char sg;               /* int */
int ga;

int use_get(void) { int v = get(); return v + 1; }
void use_get2(void) { ga = get(); }
int use_inc(int x) { int v = inc(x); ga = v; return v; }
int use_s(void) {
#if MUTANT == 1
    return (unsigned char)sget();
#else
    return sget();
#endif
}
unsigned use_b(void) { return bget(); }
int use_wide(void) { return wide() + 1; }
unsigned use_h(void) { return hget(); }
int use_g(void) { return g_as_int; }
int rd_sg(void) { return sg; }
void wr_sg(int v) { sg = v; }
