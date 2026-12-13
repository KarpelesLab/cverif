/* Each opcode pushes an operand with a different bias. The switch arms
 * have their own loop to read the operand, seven bits per byte. */
#define PUSH(op, bias)                     \
    case op: {                             \
        unsigned n = 0, b;                 \
        do {                               \
            b = *pc++;                     \
            n = (n << 7) | (b & 0x7f);     \
        } while (b & 0x80);                \
        *++sp = n + bias;                  \
        break;                             \
    }

unsigned dispatch(const unsigned char *pc, unsigned count, unsigned *sp) {
    for (;;) {
        unsigned char op = *pc++;
        switch (op) {
        case 0:
            return count;
        PUSH(1, 1)
        PUSH(2, 2)
        PUSH(3, 3)
        PUSH(4, 4)
        PUSH(5, 5)
        PUSH(6, 6)
        PUSH(7, 7)
        PUSH(8, 8)
        PUSH(9, 9)
        PUSH(10, 10)
        PUSH(11, 11)
        PUSH(12, 12)
        PUSH(13, 13)
        PUSH(14, 14)
        PUSH(15, 15)
#if MUTANT
        PUSH(16, 17)
#else
        PUSH(16, 16)
#endif
#if CASES == 24
        PUSH(17, 17)
        PUSH(18, 18)
        PUSH(19, 19)
        PUSH(20, 20)
        PUSH(21, 21)
        PUSH(22, 22)
        PUSH(23, 23)
        PUSH(24, 24)
#endif
        default:
            ++count;
            break;
        }
    }
}
