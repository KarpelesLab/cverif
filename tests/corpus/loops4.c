/* Loops that no explored path goes round: inner loops of the arms of a dispatch loop (an
   interpreter decoding the operands of some opcodes with a loop of its own, as MicroPython's
   bytecode interpreter does), which the induction cuts while it runs.  Each MUTANT changes
   one function of the binary. */
int work(int);
void emit(unsigned);

/* An unsigned operand of variable length: seven bits per byte, the high bit set on every
   byte but the last. */
#define DECODE(ip, out)                                                                        \
    do {                                                                                       \
        unsigned u_ = 0;                                                                       \
        unsigned char b_;                                                                      \
        do {                                                                                   \
            b_ = *ip++;                                                                        \
            u_ = (u_ << 7) | (b_ & 0x7f);                                                      \
        } while (b_ & 0x80);                                                                   \
        out = u_;                                                                              \
    } while (0)

/* 1: an operand pushed one too high.  2: a jump one byte short. */
int d_stack(const unsigned char *ip, int *sp) {
    for (;;) {
        unsigned char op = *ip++;
        switch (op) {
        case 0:
            return *sp;
        case 1: {
            unsigned n;
            DECODE(ip, n);
#if MUTANT == 1
            *++sp = (int)n + 1;
#else
            *++sp = (int)n;
#endif
            break;
        }
        case 2: {
            unsigned n;
            DECODE(ip, n);
#if MUTANT == 2
            ip += n - 1;
#else
            ip += n;
#endif
            break;
        }
        case 3:
            *sp = work(*sp);
            break;
        case 4: {
            unsigned n;
            DECODE(ip, n);
            sp -= n;
            break;
        }
        default:
            --sp;
            break;
        }
    }
}

/* Operands decoded with six bits per byte in one arm of the binary.  3: the shift.  4: the
   continuation bit tested is the wrong one. */
unsigned d_sum(const unsigned char *ip) {
    unsigned acc = 0;
    for (;;) {
        unsigned char op = *ip++;
        if (op == 0) {
            return acc;
        } else if (op == 1) {
            unsigned u = 0;
            unsigned char b;
            do {
                b = *ip++;
#if MUTANT == 3
                u = (u << 6) | (b & 0x7f);
#else
                u = (u << 7) | (b & 0x7f);
#endif
#if MUTANT == 4
            } while (b & 0x40);
#else
            } while (b & 0x80);
#endif
            acc += u;
        } else if (op == 2) {
            emit(acc);
        } else {
            acc ^= op;
        }
    }
}

/* Two operands, each decoded by a loop of its own, then a call with both.  5: the second
   operand passed first.  6: one value of a byte of the second operand is decoded wrong.  7: the 30th byte of
   the second operand is (no path of the bounded exploration goes that far). */
void d_pairs(const unsigned char *ip) {
    for (;;) {
        unsigned char op = *ip++;
        if (op == 0)
            return;
        unsigned a, b = 0, k = 0;
        unsigned char c;
        DECODE(ip, a);
        do {
            c = *ip++;
#if MUTANT == 6
            b = (b << 7) + (c & 0x7f) + (c == 0x81);
#else
            b = (b << 7) + (c & 0x7f);
#endif
#if MUTANT == 7
            if (++k == 30)
                b ^= 1;
#else
            ++k;
#endif
        } while (c & 0x80);
        if (k > 40)
            emit(k);
#if MUTANT == 5
        emit(b - a);
#else
        emit(a - b);
#endif
    }
}

/* The length of a word, a loop of a function the binary has inline. */
static unsigned word_len(const char *s) {
    unsigned n = 0;
    while (s[n] != ' ' && s[n] != 0)
        ++n;
    return n;
}

/* Words longer than three letters, counted by a loop of the function that has the loop of
   its callee inside.  8: a word of four letters is not counted. */
unsigned d_words(const char *s) {
    unsigned count = 0;
    while (*s != 0) {
        unsigned n = word_len(s);
#if MUTANT == 8
        if (n > 4)
#else
        if (n > 3)
#endif
            ++count;
        s += n;
        if (*s == ' ')
            ++s;
    }
    return count;
}
