/* Conditional regions without calls: the shapes that make the number of paths of a
 * function explode although each of them is a few instructions.  Verified with state
 * merging on and off (tests/paths.rs); with -DMUTANT=n one function differs from this
 * source on a single combination of arms. */

#ifndef MUTANT
#define MUTANT 0
#endif

extern int sink(int);
extern void emit(const char *s, unsigned n);
void *memcpy(void *, const void *, __SIZE_TYPE__);
void *memset(void *, int, __SIZE_TYPE__);

struct fmt {
    unsigned flags;
    int width;
    int prec;
    char fill;
    char sign;
    unsigned char base;
    unsigned char upper;
};

/* 1. A chain of range tests joined by || and &&. */
int is_ident(unsigned c) {
    return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || c == '_' || (c >= '0' && c <= '9');
}

/* 2. Independent flag tests, each a conditional update: 2^8 ways through. */
unsigned flag_cost(unsigned f, unsigned n) {
    if (f & 0x01) n += 2;
    if (f & 0x02) n += 4;
    if (f & 0x04) n ^= 0x55;
    if (f & 0x08) n <<= 1;
    if (f & 0x10) n |= 0x100;
    if (f & 0x20) n -= 7;
#if MUTANT == 1
    /* wrong on one combination of three of the tests only */
    if ((f & 0x01) && !(f & 0x02) && (f & 0x10)) n ^= 1;
#endif
    if (f & 0x40) n = ~n;
    if (f & 0x80) n >>= 3;
    return n;
}

/* 3. Slice bounds: clamp twice, then order. */
unsigned slice_len(int start, int stop, int len) {
    if (start < 0) {
        start += len;
        if (start < 0) start = 0;
    } else if (start > len) {
        start = len;
    }
    if (stop < 0) {
        stop += len;
        if (stop < 0) stop = 0;
    } else if (stop > len) {
        stop = len;
    }
#if MUTANT == 2
    /* only where the first clamp went through its inner arm and the second through its else */
    if (start == 0 && stop == len && len == 5) return 4;
#endif
    if (start > stop) stop = start;
    return (unsigned)(stop - start);
}

/* 4. Conditional expressions: min, max, absolute value. */
int mid3(int a, int b, int c) {
    int lo = a < b ? a : b;
    int hi = a < b ? b : a;
    int m = c < lo ? lo : (c > hi ? hi : c);
#if MUTANT == 3
    if (a < b && c > hi) return m + 1;
#endif
    return m < 0 ? -(m + 1) : m;
}

/* 5. Conditional stores through a pointer. */
void fmt_fix(struct fmt *f, unsigned c) {
    if (f->width < 0) {
        f->width = -f->width;
        f->flags |= 1;
    }
    if (f->prec < 0) f->prec = 6;
    if (c == 'x' || c == 'X') {
        f->base = 16;
        f->upper = c == 'X';
    } else if (c == 'o') {
        f->base = 8;
    } else {
        f->base = 10;
    }
    if (f->fill == 0) f->fill = ' ';
#if MUTANT == 4
    if (c == 'o' && f->fill == ' ' && (f->flags & 1)) f->base = 7;
#endif
    if ((f->flags & 2) && f->sign == 0) f->sign = '+';
}

/* 6. Digit value: nested ?: over ranges, then a comparison. */
int digit_of(unsigned c, unsigned base) {
    int d = c >= '0' && c <= '9' ? (int)(c - '0')
        : c >= 'a' && c <= 'z' ? (int)(c - 'a' + 10)
        : c >= 'A' && c <= 'Z' ? (int)(c - 'A' + 10)
        : -1;
#if MUTANT == 5
    if (c >= 'A' && c <= 'Z' && base == 16 && c == 'C') return 13;
#endif
    if (d < 0 || (unsigned)d >= base) return -1;
    return d;
}

/* 7. What the source must not do, inside an arm only: a division behind a test for
 * zero, a load behind a null test and a bounds test. */
int guarded(const int *p, const unsigned char *a, unsigned i, unsigned n, int num, int den) {
    int r = 0;
    if (den != 0) r = num / den;
    if (p && *p > 3) r += 5;
    if (i < n && a[i] == 0) r ^= 0x10;
#if MUTANT == 6
    /* under the arm that is only defined for den != 0 */
    if (den != 0 && num == 100 && den == 7) r += 1;
#endif
#if MUTANT == 7
    /* as if the load were made whether or not the pointer is null */
    if (!p) r += 5;
#endif
    return r;
}

/* 8. A fixed number of rounds, each with a choice of three: 3^4 ways. */
unsigned columns(const unsigned char *s) {
    unsigned col = 1, line = 0;
    for (int i = 0; i < 4; i++) {
        unsigned c = s[i];
        if (c == '\n') {
            line++;
            col = 1;
        } else if (c == '\t') {
            col = ((col - 1 + 8) & ~7u) + 1;
        } else {
            col++;
        }
    }
#if MUTANT == 8
    if (s[0] == '\t' && s[1] != '\n' && s[1] != '\t' && s[2] == '\n' && s[3] == 'q') col++;
#endif
    return line * 256 + col;
}

/* 9. Choices that only decide the arguments of a call. */
int pad_and_emit(const char *s, unsigned len, int width, unsigned flags) {
    unsigned left = 0, right = 0;
    if (width > 0 && (unsigned)width > len) {
        unsigned pad = (unsigned)width - len;
        if (flags & 1) {
            right = pad;
        } else if (flags & 2) {
            left = pad / 2;
            right = pad - left;
        } else {
            left = pad;
        }
    }
    if (flags & 4) len = len > 8 ? 8 : len;
#if MUTANT == 9
    if ((flags & 3) == 2 && (flags & 4) && width == 20) right++;
#endif
    if (left) emit(" ", left);
    emit(s, len);
    if (right) emit(" ", right);
    return (int)(left + len + right);
}

/* 10. Leaf with early returns after merged tests. */
int cmp3(int a, int b, unsigned mode) {
    if (mode & 1) {
        int t = a;
        a = b;
        b = t;
    }
    if (mode & 2) a = a < 0 ? -a - 1 : a;
    if (mode & 4) b = b < 0 ? -b - 1 : b;
#if MUTANT == 10
    if ((mode & 7) == 5 && a == b) return 1;
#endif
    if (a < b) return -1;
    if (a > b) return 1;
    return 0;
}

/* 11. A store in one arm only, to a local that is otherwise not yet written, and a
 * result that depends on which arm ran. */
int pick(int sel, int x, int y) {
    int v;
    int have = 0;
    if (sel > 0) {
        v = x;
        have = 1;
    } else if (sel < 0) {
        v = y;
        have = 1;
    }
#if MUTANT == 11
    if (sel < 0 && y == 9) return 8;
#endif
    return have ? v + 1 : 0;
}

/* 12. An arm no defined execution takes: with `c` set the division below is by zero.
 * Merged or not, the statement in that arm is not covered by any proof. */
int dead_arm(int c, int x, int y) {
    int d;
    if (c) {
        d = 0; /* DEAD */
        y += 3; /* DEAD */
    } else {
        d = x;
    }
    return y / d;
}

/* 13. A length chosen by a conditional region and handed to a library copy: the copy is
 * modelled for one length at a time, so the choice is settled there. */
void sized_copy(unsigned char *d, const unsigned char *s, unsigned wide, unsigned odd) {
    unsigned n = 2;
    if (wide) n = 4;
    if (odd) n += 1;
#if MUTANT == 12
    if (wide && odd == 7) n = 4;
#endif
    memcpy(d, s, n);
}

/* 14. The same for a fill whose length and value both come out of regions. */
void sized_fill(unsigned char *d, unsigned wide, int neg) {
    unsigned n = 3;
    unsigned char v = 0;
    if (wide) n = 8;
    if (neg) v = 0xff;
#if MUTANT == 13
    if (wide && neg == 5) v = 0xfe;
#endif
    memset(d, v, n);
}
