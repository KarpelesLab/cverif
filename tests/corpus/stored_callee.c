/* Functions without a loop of their own that store the value of a helper with a loop, which
   the binary has inline, through a pointer (`t->len = strlen(buf)`, as clang 20 and earlier
   have the program's own `strlen` inline in `set_text` of `upy_regress/libmem.c`).  The
   store's address reads only locals no other code can change, so the call is one a step from
   a cut point inside the helper resumes.  Each MUTANT changes one function of the binary. */
#include <stddef.h>

struct text {
    unsigned hash;
    size_t len;
    const char *data;
};

void use_text(const char *s, size_t n);

static size_t name_len(const char *s) {
    size_t n = 0;
#if MUTANT == 3
    while (s[n] != 0 && s[n] != ',') {
#else
    while (s[n] != 0 && s[n] != '.') {
#endif
        n++;
    }
    return n;
}

void set_name(struct text *t, const char *buf) {
    t->data = buf;
#if MUTANT == 1
    t->len = name_len(buf + 1);
#else
    t->len = name_len(buf);
#endif
    t->hash = 0;
#if MUTANT == 2
    use_text(t->data, t->len + 1);
#else
    use_text(t->data, t->len);
#endif
}

static unsigned digits(const char *s) {
    unsigned v = 0;
    while (*s >= '0' && *s <= '9') {
        v = v * 10 + (unsigned)(*s++ - '0');
    }
    return v;
}

void set_slot(unsigned *slots, int k, const char *s) {
#if MUTANT == 4
    slots[k + 1] = digits(s);
#else
    slots[k] = digits(s);
#endif
}
