/* GCC may load the limit after incrementing the counter. The C expression
 * leaves the operands unsequenced, so on a defined execution they refer
 * to distinct scalars. Equality is a boundary the compiler must preserve. */
extern int next(void);

int advance(unsigned short *size, const unsigned short *limit) {
#if MUTANT == 1
    if ((*size)++ > *limit)
#else
    if ((*size)++ >= *limit)
#endif
        return 0;
    return next();
}

/* Two full expressions fix the order. Passing the same object for both
 * arguments is now defined and distinguishes the two implementations. */
int ordered_advance(unsigned short *size, const unsigned short *limit) {
#if MUTANT == 2
    unsigned old = (*size)++;
    unsigned end = *limit;
#else
    unsigned end = *limit;
    unsigned old = (*size)++;
#endif
    return old >= end;
}
