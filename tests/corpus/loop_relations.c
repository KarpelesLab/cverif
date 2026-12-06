/* Loops whose relation needs a fact between several locations of the two sides
   (`verify::loops`, `VFact::Sum` and `VFact::Swap`).  Built with -DMUTANT=n, the binary differs
   from the source as the #if says (see tests/loops5.rs). */

#ifndef MUTANT
#define MUTANT 0
#endif

typedef struct {
    void *data;
    void (*print_strn)(void *data, const char *str, unsigned len);
} printer;

static const char pad_spaces[] = "                ";

/* MicroPython's `mp_print_strn` (py/mpprint.c), with spaces only: the total is the right pad
   plus what was printed before it, which clang keeps apart through the last loop. */
int print_padded(const printer *print, const char *str, unsigned len, unsigned flags, int width) {
    int left_pad = 0;
    int right_pad = 0;
    int pad = width - len;
    int total = 0;
    if (flags & 1) {
        left_pad = pad / 2;
#if MUTANT == 3
        right_pad = pad - left_pad + 1;
#else
        right_pad = pad - left_pad;
#endif
    } else if (flags & 2) {
        right_pad = pad;
    } else {
        left_pad = pad;
    }
    if (left_pad > 0) {
        total += left_pad;
        while (left_pad > 0) {
            int p = left_pad;
            if (p > 16) {
                p = 16;
            }
            print->print_strn(print->data, pad_spaces, p);
            left_pad -= p;
        }
    }
    if (len) {
        print->print_strn(print->data, str, len);
        total += len;
    }
    if (right_pad > 0) {
#if MUTANT == 1
        total += pad;
#else
        total += right_pad;
#endif
        while (right_pad > 0) {
            int p = right_pad;
            if (p > 16) {
                p = 16;
            }
            print->print_strn(print->data, pad_spaces, p);
#if MUTANT == 2
            if (p == 16) {
                total--;
            }
#endif
            right_pad -= p;
        }
    }
    return total;
}

int obj_equal(void *a, void *b);
void *binary_op(unsigned op, void *a, void *b);
extern char const_true;

/* MicroPython's `mp_seq_cmp_objs` (py/sequence.c): the operands are swapped on some paths
   into the loop, and clang keeps the lengths unswapped for the test after it. */
int seq_cmp(unsigned op, void *const *items1, unsigned len1, void *const *items2, unsigned len2) {
    if (op == 2 && len1 != len2) {
        return 0;
    }
    if (op == 0 || op == 1) {
        void *const *t = items1;
        items1 = items2;
        items2 = t;
#if MUTANT != 5
        unsigned n = len1;
        len1 = len2;
        len2 = n;
#endif
        if (op == 0) {
            op = 4;
        } else {
            op = 5;
        }
    }
    unsigned len = len1 < len2 ? len1 : len2;
    for (unsigned i = 0; i < len; i++) {
        if (obj_equal(items1[i], items2[i])) {
            continue;
        }
        if (op == 2) {
            return 0;
        }
        return binary_op(op, items1[i], items2[i]) == &const_true;
    }
    if (len1 != len2) {
#if MUTANT == 4
        if (len1 > len2) {
#else
        if (len1 < len2) {
#endif
            return 0;
        }
    } else if (op == 4) {
        return 0;
    }
    return 1;
}
