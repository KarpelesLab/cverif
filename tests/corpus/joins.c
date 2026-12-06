/* Functions whose paths multiply at conditionals that state merging cannot join (a call on
 * a side, a callee the source follows), but whose paths meet again at a statement: proved
 * segment by segment with cut points at those joins (tests/joins.rs).  With -DMUTANT=n one
 * function differs from this source on one combination of conditionals only. */

#ifndef MUTANT
#define MUTANT 0
#endif

extern int ext(int);
extern void note(int, int);

/* 1. The test-then-call shape: 2^12 ways through, each conditional joined after its call. */
int steps(unsigned a, int b) {
    int n = b;
    if (a & 0x001) n += ext(1);
    if (a & 0x002) n += ext(2);
    if (a & 0x004) n ^= ext(3);
    if (a & 0x008) n += ext(4);
    if (a & 0x010) n -= ext(5);
#if MUTANT == 1
    /* wrong on one combination of three of the tests only */
    if ((a & 0x001) && !(a & 0x004) && (a & 0x010)) n += 1;
#endif
    if (a & 0x020) n += ext(6);
    if (a & 0x040) n |= ext(7);
    if (a & 0x080) n += ext(8);
    if (a & 0x100) n += ext(9);
    if (a & 0x200) n += ext(10);
    if (a & 0x400) n -= ext(11);
    if (a & 0x800) n += ext(12);
#if MUTANT == 5
    /* wrong where the first two tests fail and the last succeeds: far from the paths the
     * exploration path by path reaches within its budget */
    if (!(a & 0x001) && !(a & 0x002) && (a & 0x800)) n ^= 4;
#endif
    return n;
}

/* 2. A code emitter: helpers the compiler inlines, each with tests of its own, and the
 * encoding of an operand that depends on the pass. */
struct scope {
    unsigned short stack_size;
};

struct em {
    unsigned char pass;
    unsigned char suppress;
    unsigned char overflow;
    int depth;
    struct scope *scope;
    unsigned off;
    unsigned char *code;
    unsigned *labels;
    unsigned char scratch[4];
};

static void em_adjust(struct em *e, int delta) {
    if (e->pass == 1) {
        return;
    }
    e->depth += delta;
    if (e->depth > e->scope->stack_size) {
        e->scope->stack_size = e->depth;
    }
}

static unsigned char *em_cur(struct em *e, unsigned n) {
    if (e->suppress) {
        return e->scratch;
    }
    if (e->pass < 4) {
        e->off += n;
        return e->scratch;
    }
    unsigned char *c = e->code + e->off;
    e->off += n;
    return c;
}

void em_label(struct em *e, int adj, unsigned char op, unsigned label) {
    em_adjust(e, adj);
    if (e->suppress) {
        return;
    }
    const int is_signed = op <= 0x40;
    unsigned wide = 1;
    int rel = 0;
    if (e->pass >= 3) {
        rel = (int)e->labels[label] - (int)e->off - 2;
        if ((is_signed && -64 <= rel && rel <= 63) || (!is_signed && (unsigned)rel <= 127)) {
            wide = 0;
        }
        rel -= wide;
    }
    unsigned char *c = em_cur(e, 2 + wide);
    c[0] = op;
    if (wide == 0) {
        if (is_signed) {
            rel += 0x40;
        }
        c[1] = rel;
    } else {
        if (is_signed) {
            rel += 0x4000;
        }
#if MUTANT == 2
        if (e->pass == 4 && !(0 <= rel && rel <= 0x7ffe)) {
#else
        if (e->pass == 4 && !(0 <= rel && rel <= 0x7fff)) {
#endif
            e->overflow = 1;
        }
        c[1] = 0x80 | (rel & 0x7f);
        c[2] = rel >> 7;
    }
}

/* 3. Guards that return early, then tests with calls between them, on locals the calls
 * cannot see. */
int classify(int kind, int x, int y) {
    int r = 0;
    if (kind < 0) {
        return -1;
    }
    if (x > y) {
        note(1, x);
        r = x - y;
    } else {
        note(2, y);
        r = y - x;
    }
    if (kind & 1) {
        r += ext(r);
    }
    if (kind & 2) {
        note(3, r);
#if MUTANT == 3
        r = r * 2 + (x > y);
#else
        r = r * 2;
#endif
    }
    if (kind & 4) {
        r ^= ext(x + y);
    }
    if (kind & 8) {
        note(4, r);
    } else {
        note(5, r);
    }
    if (kind & 16) {
        r -= ext(kind);
    }
    return r;
}

/* 4. A formatter: a loop over a format string whose body is a chain of tests that each join
 * again before the next, with calls on their sides. */
extern void put(const char *s, unsigned n);
extern void pad(int n, char c);

int fmt_loop(const char *f, int x) {
    int n = 0;
    while (*f) {
        int width = 0;
        int left = 0;
        char fill = ' ';
        if (*f != '%') {
            put(f, 1);
            n++;
            f++;
            continue;
        }
        f++;
        if (*f == '-') {
            left = 1;
            f++;
        }
        if (*f == '0') {
            fill = '0';
            f++;
        }
        if (*f == '+') {
            left |= 2;
            f++;
        }
        if (*f == ' ') {
            left |= 4;
            f++;
        }
        if (*f == '#') {
            left |= 8;
            f++;
        }
        if (*f >= '1' && *f <= '9') {
            width = *f - '0';
            f++;
        }
        if (*f == '.') {
            f++;
            if (*f >= '0' && *f <= '9') {
                width += *f - '0';
                f++;
            }
        }
        if (left & 2) {
            put("+", 1);
        } else if (left & 4) {
            put(" ", 1);
        }
        if (left & 8) {
            note(left, width);
        }
        if (!(left & 1) && width > 1) {
            pad(width - 1, fill);
        }
        if (*f == 'd') {
            note(x, 10);
            n += 2;
        } else if (*f == 'x') {
            note(x, 16);
            n += 3;
        } else if (*f == 'c') {
            put(f, 1);
            n += 1;
        }
#if MUTANT == 4
        if ((left & 1) && width > 2) {
#else
        if ((left & 1) && width > 1) {
#endif
            pad(width - 1, ' ');
        }
        if (*f) {
            f++;
        }
    }
    return n;
}

/* 5. A formatter whose width and precision are digit loops inside the loop over the format:
 * reached only on the paths that pass a '%', its flags and a digit. */
int fmt_digits(const char *f, int x) {
    int n = 0;
    for (;;) {
        const char *s = f;
        while (*s != '\0' && *s != '%') {
            ++s;
        }
        if (s > f) {
            put(f, s - f);
            n += s - f;
            f = s;
        }
        if (*f == '\0') {
            break;
        }
        ++f;
        int flags = 0;
        char fill = ' ';
        while (*f != '\0') {
            if (*f == '-') {
                flags |= 1;
            } else if (*f == '+') {
                flags |= 2;
            } else if (*f == '0') {
                flags |= 4;
                fill = '0';
            } else {
                break;
            }
            ++f;
        }
        int width = 0;
        for (; '0' <= *f && *f <= '9'; ++f) {
#if MUTANT == 6
            width = width * 10 + *f - '0' + (width > 100);
#else
            width = width * 10 + *f - '0';
#endif
        }
        int prec = -1;
        if (*f == '.') {
            ++f;
            prec = 0;
            for (; '0' <= *f && *f <= '9'; ++f) {
                prec = prec * 10 + *f - '0';
            }
        }
        if (*f == '\0') {
            break;
        }
        if (flags & 2) {
            put("+", 1);
        }
        if (width > 1 && !(flags & 1)) {
            pad(width - 1, fill);
        }
        if (*f == 'd') {
            note(x, prec);
        } else if (*f == 's') {
            put(f, 1);
        }
        if (width > 1 && (flags & 1)) {
            pad(width - 1, ' ');
        }
        n += width;
        ++f;
    }
    return n;
}

/* 6. Zero fill by words then halves and bytes: the binary counts words with an end pointer
 * where the source counts down. */
void *fill(void *s, int c, unsigned n) {
    if (c == 0 && ((unsigned long)s & 3) == 0) {
        unsigned *w = s;
#if MUTANT == 8
        /* one word too many, for sizes no exploration path by path reaches */
        for (unsigned i = (n >> 2) + (n > 4000); i > 0; i--) {
#else
        for (unsigned i = n >> 2; i > 0; i--) {
#endif
            *w++ = 0;
        }
        if (n & 2) {
            *(unsigned short *)w = 0;
            w = (unsigned *)((unsigned short *)w + 1);
        }
#if MUTANT == 7
        if ((n & 1) && n > 4) {
#else
        if (n & 1) {
#endif
            *(unsigned char *)w = 0;
        }
    } else {
        unsigned char *b = s;
        for (; n > 0; n--) {
            *b++ = c;
        }
    }
    return s;
}

/* 7. A prefix written into a local buffer a byte at a time through a moving pointer, from a
 * character passed as an int (MicroPython's mp_print_mp_int): the binary keeps the buffer
 * in its frame, partly written, and the character as its low byte only; conditionals with
 * calls after it.  MUTANT 9 writes another letter on one way through; MUTANT 10 hands over
 * the whole int where the source hands over its low byte. */
extern void emit(const char *s, unsigned n);

int fmt_prefix(int flags, int base, int base_char, int width) {
    char buf[4];
    char *p = buf;
    int n = 0;
    if (ext(flags) >= 0) {
        if (flags & 1) {
            *p++ = '+';
        } else if (flags & 2) {
            *p++ = ' ';
        }
    }
    if (flags & 4) {
        if (base == 2) {
            *p++ = '0';
            *p++ = base_char + 'b' - 'a';
        } else if (base == 8) {
            *p++ = '0';
            if (flags & 8) {
#if MUTANT == 9
                *p++ = base_char + 'p' - 'a';
#else
                *p++ = base_char + 'o' - 'a';
#endif
            }
        } else if (base == 16) {
            *p++ = '0';
            *p++ = base_char + 'x' - 'a';
        }
    }
    *p = '\0';
    int len = p - buf;
    p = buf;
    if (flags & 16) {
        n += ext(width);
    }
    if (flags & 32) {
        n += ext(width + 1);
    }
    if (flags & 64) {
        n += ext(width + 2);
    }
    if (flags & 128) {
        n += ext(width + 3);
    }
    if (flags & 256) {
        n += ext(width + 4);
    }
    if (flags & 512) {
        n += ext(width + 5);
    }
    if (flags & 1024) {
        n += ext(width + 6);
    }
    if (flags & 2048) {
        n += ext(width + 7);
    }
    emit(p, len);
#if MUTANT == 10
    note(n, base_char);
#else
    note(n, (unsigned char)base_char);
#endif
    return n + len;
}

/* A flag word the source sets a bit in on one way through (`flags |= 16` where `prec > 1`,
 * as MicroPython's mp_print_mp_int): gcc -O2 tests `prec > 1` once and keeps two copies of
 * the code after the join, in the one where the bit is set holding the flags as they came in
 * and setting the bit itself where it hands the word on.  The relation there keeps the word
 * on every bit but that one.  (Conditionals with calls after it: too many paths to take one
 * by one.)  MUTANT 11 does not set the bit (the binary then tests the caller's); MUTANT 12
 * hands the word on with the bit clear. */
int fmt_pad(int flags, char fill, int width, int prec, int v) {
    char sign = 0;
    int n;
    if ((flags & 3) == 0 && fill == '0') {
        if (prec > width) {
            width = prec;
        }
        prec = 0;
    }
#if MUTANT != 11
    if (prec > 1) {
        flags |= 16;
    }
#endif
    if (flags & 16) {
        n = ext(v);
        if (n < 0) {
            sign = '-';
            n = -n;
        }
    } else {
        n = ext(v + 1);
    }
    int before = 0, after = 0;
    if (prec > 1) {
        int w = n;
        if (w < prec) {
            w = prec;
        }
        if ((flags & 16) && sign) {
            w++;
        }
        if (w < width) {
            if (flags & 1) {
                after = width - w;
            } else {
                before = width - w;
            }
        }
        fill = '0';
        flags &= ~1;
    }
    int len = 0;
    if (before) {
        len += ext(before);
    }
    if ((flags & 16) && sign) {
        note(sign, 1);
        width--;
    }
    if (prec > 1) {
        width = prec;
    }
#if MUTANT == 12
    note(flags & ~16, fill);
#else
    note(flags, fill);
#endif
    len += ext(width);
    if (after) {
        len += ext(after);
    }
    if (v & 0x100) {
        len += ext(1);
    }
    if (v & 0x200) {
        len += ext(2);
    }
    if (v & 0x400) {
        len += ext(3);
    }
    if (v & 0x800) {
        len += ext(4);
    }
    if (v & 0x1000) {
        len += ext(5);
    }
    if (v & 0x2000) {
        len += ext(6);
    }
    return len + n;
}
