/* Calls of functions of the unit that store only through a pointer parameter (issue #266).
 *
 * `parse` is the shape of secp256k1's `secp256k1_eckey_pubkey_parse`: it tests `pub[0]`,
 * calls a function that fills a local from the bytes after it, and reads `pub[0]` again.
 * GCC knows from the callee's body that the call stores only in the local, and reads the
 * byte once.  The other functions are the same caller around callees that store somewhere
 * else too, or given something else than a local of its own: there the byte is read again,
 * and a binary built with -DMUTANT=n, which keeps what it read before the call in the
 * function that n names (see tests/callee_writes.rs), is not the source's.  The last four
 * are about what such a call leaves alone and what it does not: a store through a pointer
 * the callee returned, the objects of the program and a second local the callee reads, and
 * two locals stored in.
 */

#ifndef MUTANT
#define MUTANT 0
#endif

typedef struct {
    unsigned n[10];
} fe;

struct sink {
    unsigned char *out;
    fe value;
};

int set_xo(void *elem, const fe *x, int odd);
void publish(const fe *x);
const unsigned char *where(void);
void note(const fe *r);
void flags_of(unsigned *flags);

extern const fe *last;
extern unsigned shared;

static unsigned count;

/* Stores through `r`, and nowhere else. */
__attribute__((noinline)) static int set_b32(fe *r, const unsigned char *a)
{
    unsigned i;
    for (i = 0; i < 10; i++) {
        r->n[i] = (unsigned)a[3 * i] | ((unsigned)a[3 * i + 1] << 8) | ((unsigned)a[3 * i + 2] << 16);
    }
    return !((r->n[9] == 0x3FFFFFu) & (r->n[0] >= 0x3FFFC2Fu));
}

/* The same in two levels: the pointer is handed on. */
__attribute__((noinline)) static void set_mod(fe *r, const unsigned char *a)
{
    unsigned *p = r->n;
    unsigned *end = p + 10;
    while (p != end) {
        *p++ = (unsigned)a[0] | ((unsigned)a[1] << 8);
        a += 2;
    }
}

__attribute__((noinline)) static int set_limit(fe *r, const unsigned char *a)
{
    set_mod(r, a);
    return !((r->n[9] == 0x3FFFu) & (r->n[0] >= 0x3C2Fu));
}

/* Through its second pointer too: the byte before the ones it reads. */
__attribute__((noinline)) static int set_both(fe *r, unsigned char *a)
{
    set_mod(r, a);
    a[-1] ^= 1;
    return r->n[9] != 0x3FFFu;
}

/* The same, one level further down. */
__attribute__((noinline)) static int set_deep(fe *r, unsigned char *a)
{
    return set_both(r, a) & 1;
}

/* To an object of the file. */
__attribute__((noinline)) static int set_counting(fe *r, const unsigned char *a)
{
    set_mod(r, a);
    count++;
    return r->n[9] != 0x3FFFu;
}

/* Calls a function defined elsewhere. */
__attribute__((noinline)) static int set_noting(fe *r, const unsigned char *a)
{
    set_mod(r, a);
    note(r);
    return r->n[9] != 0x3FFFu;
}

/* Through a pointer it finds in what its parameter points to. */
__attribute__((noinline)) static int set_sink(struct sink *s, const unsigned char *a)
{
    set_mod(&s->value, a);
    s->out[0] ^= 1;
    return s->value.n[9] != 0x3FFFu;
}

/* Returns a pointer into what it is given. */
__attribute__((noinline)) static unsigned *set_at(fe *r, const unsigned char *a)
{
    unsigned i;
    for (i = 0; i < 10; i++) {
        r->n[i] = a[i];
    }
    return &r->n[1];
}

/* Reads an object of the program. */
__attribute__((noinline)) static int set_shared(fe *r, const unsigned char *a)
{
    unsigned i;
    for (i = 0; i < 10; i++) {
        r->n[i] = a[i] + shared;
    }
    return r->n[3] != 5;
}

/* Through two parameters. */
__attribute__((noinline)) static void set_two(fe *r, fe *s, const unsigned char *a)
{
    unsigned i;
    for (i = 0; i < 10; i++) {
        r->n[i] = a[i];
        s->n[i] = a[i + 1];
    }
}

/* Reads what its second parameter points to. */
__attribute__((noinline)) static void set_copy(fe *r, const fe *s)
{
    unsigned i;
    for (i = 0; i < 10; i++) {
        r->n[i] = s->n[i] * 3;
    }
}

int parse(void *elem, const unsigned char *pub, unsigned size)
{
    if (size == 33 && (pub[0] == 2 || pub[0] == 3)) {
        fe x;
        return set_b32(&x, pub + 1) && set_xo(elem, &x, pub[0] == 3);
    }
    return 0;
}

int parse_limit(void *elem, const unsigned char *pub, unsigned size)
{
    if (size == 33 && (pub[0] == 2 || pub[0] == 3)) {
        fe x;
        return set_limit(&x, pub + 1) && set_xo(elem, &x, pub[0] == 3);
    }
    return 0;
}

/* Another local, which a function defined elsewhere was given: the callee can reach it,
   and stores nothing in it. */
int parse_flags(void *elem, const unsigned char *pub, unsigned size)
{
    unsigned flags[2];
    fe x;
    flags_of(flags);
    if (size != 33 || !(flags[0] & 1)) {
        return 0;
    }
    return set_b32(&x, pub + 1) && set_xo(elem, &x, (flags[0] & 2) != 0);
}

int parse_both(void *elem, unsigned char *pub, unsigned size)
{
    if (size == 33 && (pub[0] == 2 || pub[0] == 3)) {
        fe x;
#if MUTANT == 1
        unsigned char tag = pub[0];
        return set_both(&x, pub + 1) && set_xo(elem, &x, tag == 3);
#else
        return set_both(&x, pub + 1) && set_xo(elem, &x, pub[0] == 3);
#endif
    }
    return 0;
}

int parse_deep(void *elem, unsigned char *pub, unsigned size)
{
    if (size == 33 && (pub[0] == 2 || pub[0] == 3)) {
        fe x;
#if MUTANT == 2
        unsigned char tag = pub[0];
        return set_deep(&x, pub + 1) && set_xo(elem, &x, tag == 3);
#else
        return set_deep(&x, pub + 1) && set_xo(elem, &x, pub[0] == 3);
#endif
    }
    return 0;
}

int parse_counting(void *elem, const unsigned char *pub, unsigned size)
{
    unsigned before = count;
    fe x;
    if (size != 33 || (before & 2)) {
        return 0;
    }
#if MUTANT == 3
    return set_counting(&x, pub + 1) && set_xo(elem, &x, before & 1);
#else
    return set_counting(&x, pub + 1) && set_xo(elem, &x, count & 1);
#endif
}

int parse_noting(void *elem, const unsigned char *pub, unsigned size)
{
    if (size == 33 && (pub[0] == 2 || pub[0] == 3)) {
        fe x;
#if MUTANT == 4
        unsigned char tag = pub[0];
        return set_noting(&x, pub + 1) && set_xo(elem, &x, tag == 3);
#else
        return set_noting(&x, pub + 1) && set_xo(elem, &x, pub[0] == 3);
#endif
    }
    return 0;
}

int parse_sink(void *elem, unsigned char *pub, unsigned size)
{
    if (size == 33 && (pub[0] == 2 || pub[0] == 3)) {
        struct sink s;
        s.out = pub;
#if MUTANT == 5
        unsigned char tag = pub[0];
        return set_sink(&s, pub + 1) && set_xo(elem, &s.value, tag == 3);
#else
        return set_sink(&s, pub + 1) && set_xo(elem, &s.value, pub[0] == 3);
#endif
    }
    return 0;
}

/* The callee is given a pointer of the caller's caller, which may point at the byte. */
int parse_out(fe *out, const unsigned char *pub, unsigned size)
{
    if (size == 33 && (pub[0] == 2 || pub[0] == 3)) {
#if MUTANT == 6
        unsigned char tag = pub[0];
        return set_b32(out, pub + 1) && set_xo(0, out, tag == 3);
#else
        return set_b32(out, pub + 1) && set_xo(0, out, pub[0] == 3);
#endif
    }
    return 0;
}

/* Both pointers from one: the callee stores where the byte is. */
int parse_buf(void *elem, unsigned *buf, unsigned size)
{
    const unsigned char *pub = (const unsigned char *)buf;
    if (size == 33 && (pub[0] == 2 || pub[0] == 3)) {
#if MUTANT == 7
        unsigned char tag = pub[0];
        return set_b32((fe *)buf, pub + 40) && set_xo(elem, (const fe *)buf, tag == 3);
#else
        return set_b32((fe *)buf, pub + 40) && set_xo(elem, (const fe *)buf, pub[0] == 3);
#endif
    }
    return 0;
}

/* The local was given to a function defined elsewhere before the call: a pointer got
   since may point into it. */
int parse_published(void *elem, const unsigned char *pub, unsigned size)
{
    fe x;
    const unsigned char *q;
    unsigned char tag;
    x.n[0] = size;
    publish(&x);
    q = where();
    tag = q[0];
    if (tag != 2 && tag != 3) {
        return 0;
    }
#if MUTANT == 8
    return set_b32(&x, pub + 1) && set_xo(elem, &x, tag == 3);
#else
    return set_b32(&x, pub + 1) && set_xo(elem, &x, q[0] == 3);
#endif
}

/* The same, its address stored in an object of the program. */
int parse_stored(void *elem, const unsigned char *pub, unsigned size)
{
    fe x;
    const unsigned char *q;
    unsigned char tag;
    int r;
    x.n[0] = size;
    last = &x;
    q = where();
    tag = q[0];
    if (tag != 2 && tag != 3) {
        last = 0;
        return 0;
    }
#if MUTANT == 9
    r = set_b32(&x, pub + 1) && set_xo(elem, &x, tag == 3);
#else
    r = set_b32(&x, pub + 1) && set_xo(elem, &x, q[0] == 3);
#endif
    last = 0;
    return r;
}

/* What is read again is the local the callee stores in. */
int parse_own(void *elem, const unsigned char *pub, unsigned size)
{
    fe x;
    x.n[0] = size;
    if (size != 2 && size != 3) {
        return 0;
    }
#if MUTANT == 10
    return set_b32(&x, pub + 1) && set_xo(elem, &x, size == 3);
#else
    return set_b32(&x, pub + 1) && set_xo(elem, &x, x.n[0] == 3);
#endif
}

/* The callee returns a pointer into the local, and the caller stores through it. */
int parse_returned(void *elem, const unsigned char *pub, unsigned size)
{
    fe x;
    unsigned *p;
    x.n[1] = size;
    p = set_at(&x, pub + 1);
#if MUTANT == 11
    {
        unsigned v = x.n[1];
        *p = 7;
        return set_xo(elem, &x, v == 3);
    }
#else
    *p = 7;
    return set_xo(elem, &x, x.n[1] == 3);
#endif
}

/* The callee reads an object of the program that the caller stores before the call. */
int parse_shared(void *elem, const unsigned char *pub, unsigned size)
{
    fe x;
    int ok;
#if MUTANT == 12
    ok = set_shared(&x, pub + 1);
    shared = size;
#else
    shared = size;
    ok = set_shared(&x, pub + 1);
#endif
    return ok && set_xo(elem, &x, pub[0] == 3);
}

/* Two locals stored in: neither is what it was, the byte is. */
int parse_two(void *elem, const unsigned char *pub, unsigned size)
{
    fe x, y;
    y.n[0] = size;
    if (pub[0] != 2 && pub[0] != 3) {
        return 0;
    }
    set_two(&x, &y, pub + 1);
#if MUTANT == 13
    return set_xo(elem, &x, size == 3) + (pub[0] == 3);
#else
    return set_xo(elem, &x, y.n[0] == 3) + (pub[0] == 3);
#endif
}

/* A second local that the callee only reads: it is what it was after the call, and must
   hold at the call what the source's holds. */
int parse_copy(void *elem, const unsigned char *pub, unsigned size)
{
    fe x, y;
    unsigned i;
    for (i = 0; i < 10; i++) {
        y.n[i] = pub[i];
    }
#if MUTANT == 14
    y.n[0] = size + 1;
    set_copy(&x, &y);
    return set_xo(elem, &x, size == 3);
#else
    y.n[0] = size;
    set_copy(&x, &y);
    return set_xo(elem, &x, y.n[0] == 3);
#endif
}
