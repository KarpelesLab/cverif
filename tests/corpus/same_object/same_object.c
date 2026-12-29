/* A pointer and what is reached from it by a constant offset are in one object (C11
   6.5.6p8), issue #279.

   Each function reads through a pointer it loads from memory, stores to a declared object
   by name and reads through the pointer again (or the other way round).  A compiler folds
   the second read into the first where the two cannot share a byte: where the pointer
   would have to start outside the object for the offset to land on the member stored.

   Built with -DFOLD every function makes that fold by hand, wherever it is: the code is
   then right exactly where no defined execution has the two accesses share a byte, and
   wrong where the pointer may point into the object (the comment beside each function
   says where `t` would have to point).  tests/same_object.rs holds which is which.  */

struct cmd { unsigned char type; const char *msg; const char *sub; }; /* 12 bytes: msg at 4, sub at 8 */
struct big { const char *a[200]; };                                   /* 800 bytes */
struct sh { unsigned short a[3]; unsigned short last; };              /* 8 bytes: last at 6 */
struct row { int k; const char *s[4]; };                              /* 20 bytes: s at 4 */
struct node { int a; int b; const char *c; };                         /* 12 bytes: b at 4, c at 8 */

struct cmd g;
struct big G;
struct cmd ga[4];
unsigned char gb[12];
struct sh gs;
struct node gn;

const char *const *tab;
const char **wtab;
unsigned char *bp;
unsigned short *sp;
struct row *rows;
int *mp;

extern void sink(const char **);

#ifdef FOLD
#define AGAIN(e) a
#else
#define AGAIN(e) (e)
#endif

/* `a = t[K]; STORE = x; return a == t[K];` */
#define RD(name, K, STORE)                                                                         \
    int name(const char *x)                                                                        \
    {                                                                                              \
        const char *const *t = tab;                                                                \
        const char *a = t[K];                                                                      \
        STORE = x;                                                                                 \
        return a == AGAIN(t[K]);                                                                   \
    }

/* g.msg is bytes 4..8 of the 12 of g */
RD(msg_116, 116, g.msg) /* t = g - 460: outside (the issue's f) */
RD(msg_2, 2, g.msg)     /* t = g - 4: outside */
RD(msg_1, 1, g.msg)     /* t = g: may (the issue's h) */
RD(msg_0, 0, g.msg)     /* t = g + 4: may */
RD(msg_m1, -1, g.msg)   /* t = g + 8: may */
RD(msg_m2, -2, g.msg)   /* t = g + 12, one past the end: may */
RD(msg_m3, -3, g.msg)   /* t = g + 16: outside */

/* g.sub is bytes 8..12 */
RD(sub_3, 3, g.sub)   /* t = g - 4: outside */
RD(sub_2, 2, g.sub)   /* t = g: may */
RD(sub_m1, -1, g.sub) /* t = g + 12, one past the end: may */
RD(sub_m2, -2, g.sub) /* t = g + 16: outside */

/* an object larger than the offset: what counts is where t would start */
RD(big_2, 116, G.a[2])     /* t = G - 456: outside */
RD(big_115, 116, G.a[115]) /* t = G - 4: outside */
RD(big_116, 116, G.a[116]) /* t = G: may */
RD(big_120, 116, G.a[120]) /* t = G + 16: may */

/* an array of structures: ga[2].msg is bytes 28..32 of the 48 of ga */
RD(arr_8, 8, ga[2].msg)   /* t = ga - 4: outside */
RD(arr_7, 7, ga[2].msg)   /* t = ga: may */
RD(arr_m5, -5, ga[2].msg) /* t = ga + 48, one past the end: may */
RD(arr_m6, -6, ga[2].msg) /* t = ga + 52: outside */

/* the pointer's own steps add up: t + 100 and then 16 more */
int sum_116(const char *x) /* outside */
{
    const char *const *t = tab;
    const char *a = (t + 100)[16];
    g.msg = x;
    return a == AGAIN((t + 100)[16]);
}
int step_116(const char *x) /* t[16] is 64 bytes past t, and with its own 4 more than g holds: outside */
{
    const char *const *t = tab + 100;
    const char *a = t[16];
    g.msg = x;
    return a == AGAIN(t[16]);
}

/* bytes: gb[11] is the last of the 12 of gb */
#define RDB(name, K, STORE)                                                                        \
    int name(unsigned char x)                                                                      \
    {                                                                                              \
        unsigned char *t = bp;                                                                     \
        unsigned char a = t[K];                                                                    \
        STORE = x;                                                                                 \
        return a == AGAIN(t[K]);                                                                   \
    }
RDB(byte_12, 12, gb[11])  /* t = gb - 1: outside */
RDB(byte_11, 11, gb[11])  /* t = gb: may */
RDB(byte_m12, -12, gb[0]) /* t = gb + 12, one past the end: may */
RDB(byte_m13, -13, gb[0]) /* t = gb + 13: outside */

/* half words: gs.last is bytes 6..8 of the 8 of gs */
#define RDS(name, K, STORE)                                                                        \
    int name(unsigned short x)                                                                     \
    {                                                                                              \
        unsigned short *t = sp;                                                                    \
        unsigned short a = t[K];                                                                   \
        STORE = x;                                                                                 \
        return a == AGAIN(t[K]);                                                                   \
    }
RDS(half_4, 4, gs.last) /* t = gs - 2: outside */
RDS(half_3, 3, gs.last) /* t = gs: may */

/* a variable index, which the path bounds: t[1] is among them */
int var_4(const char *x, unsigned i)
{
    const char *const *t = tab;
    if (i >= 4)
        return 0;
    const char *a = t[i];
    g.msg = x;
    return a == AGAIN(t[i]);
}

/* the order turned round: a store through the pointer, then a read of the object */
#ifdef FOLD
#define WR(name, K)                                                                                \
    const char *name(const char *x)                                                                \
    {                                                                                              \
        const char **t = wtab;                                                                     \
        const char *a = g.msg;                                                                     \
        t[K] = x;                                                                                  \
        return a;                                                                                  \
    }
#else
#define WR(name, K)                                                                                \
    const char *name(const char *x)                                                                \
    {                                                                                              \
        const char **t = wtab;                                                                     \
        t[K] = x;                                                                                  \
        return g.msg;                                                                              \
    }
#endif
WR(wr_116, 116) /* outside */
WR(wr_2, 2)     /* t = g - 4: outside */
WR(wr_1, 1)     /* t = g: may */

/* a local the outside world knows, in place of the global: loc[1] is bytes 4..8 of 12 */
#define LO(name, K)                                                                                \
    int name(const char *x)                                                                        \
    {                                                                                              \
        const char *loc[3];                                                                        \
        sink(loc);                                                                                 \
        const char *const *t = tab;                                                                \
        const char *a = t[K];                                                                      \
        loc[1] = x;                                                                                \
        int r = a == AGAIN(t[K]);                                                                  \
        sink(loc);                                                                                 \
        return r;                                                                                  \
    }
LO(loc_116, 116) /* outside */
LO(loc_2, 2)     /* t = loc - 4: outside */
LO(loc_1, 1)     /* t = loc: may */
LO(loc_m2, -2)   /* t = loc + 12, one past the end: may */

/* through an element of an array of structures and a member of it */
#define RW(name, I, J, STORE)                                                                      \
    int name(const char *x)                                                                        \
    {                                                                                              \
        struct row *r = rows;                                                                      \
        const char *a = r[I].s[J];                                                                 \
        STORE = x;                                                                                 \
        return a == AGAIN(r[I].s[J]);                                                              \
    }
RW(row_3_1, 3, 1, g.msg) /* 68 bytes past r: outside */
RW(row_0_2, 0, 2, g.sub) /* r + 12 is g + 8 for r = g - 4: outside */

/* from a pointer to a member to the structure that holds it, and on to another member:
   p may be &gn.b, and the member c of the structure around it is then gn.c */
#define OUTER(p) ((struct node *)((char *)(p)-4))
int cont_c(const char *x)
{
    int *p = mp;
    const char *a = OUTER(p)->c;
    gn.c = x;
    return a == AGAIN(OUTER(p)->c);
}

/* a pointer made from an integer may point anywhere: no arithmetic on a pointer led to it */
int int_116(const char *x)
{
    const char *const *t = (const char *const *)((unsigned long)tab + 464);
    const char *a = *t;
    g.msg = x;
    return a == AGAIN(*t);
}

/* ----- objects whose extent the source does not say: nothing is taken of them ----- */

/* a flexible array member with the elements its initializer gives: gf is 16 bytes, its
   type 4, and t = &gf.n has gf.d[1] at t[2] */
struct fam { const char *n; const char *d[]; };
struct fam gf = { 0, { 0, 0, 0 } };
RD(fam_2, 2, gf.d[1]) /* t = gf: may */

/* objects put side by side in a section, to be walked as one table from the first */
struct cmd s0 __attribute__((section(".cmds")));
struct cmd s1 __attribute__((section(".cmds")));
RD(sec_m4, -4, s0.msg) /* t = s0 + 20, which is s1 + 8 where s1 follows s0: may */

/* a declaration alone: the object is another unit's, or a place the linker script names */
extern struct cmd lnk;
RD(ext_m3, -3, lnk.msg) /* t = lnk + 16: may, where what is there is longer than its declaration */

/* a weak definition, which the link may replace */
__attribute__((weak)) struct cmd wk;
RD(weak_m3, -3, wk.msg) /* t = wk + 16: may, where what replaces it is longer */

/* ----- an element of a flexible array member, by name ----- */

struct counts { unsigned n; unsigned d[]; };
struct counts gc = { 3, { 10, 20, 30 } };
#ifdef FOLD
void fam_set(unsigned x) { (void)x; }
unsigned fam_get(void) { return 7; }
unsigned fam_at(unsigned i) { return i < gc.n ? 7 : 0; }
#else
void fam_set(unsigned x) { gc.d[1] = x; }
unsigned fam_get(void) { return gc.d[2]; }
unsigned fam_at(unsigned i) { return i < gc.n ? gc.d[i] : 0; }
#endif

/* ----- the address of an element is no access to it ----- */

unsigned char one;
int **ipp;
/* &p[4] may be the address one past an array of four, which `one` follows: it is then
   equal to &one (C11 6.5.9p6) */
int past_index(void)
{
    int *p = *ipp;
    int *e = &p[4];
    one = 1;
#ifdef FOLD
    (void)e;
    return 0;
#else
    return (void *)e == (void *)&one;
#endif
}
