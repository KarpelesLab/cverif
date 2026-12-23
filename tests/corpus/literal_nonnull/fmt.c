/* A function that returns a string literal or a null pointer, inline in a caller that tests
 * its result against NULL (issue #238, OneKey's `formatProtocol`).  The compiler deletes the
 * test of the literal, and the literal with it: nothing of it is left in the binary. */
typedef unsigned char uint8_t;
typedef unsigned short uint16_t;
typedef unsigned int uint32_t;
#define NULL ((void *)0)
void *memset(void *, int, unsigned);
unsigned strlen(const char *);

static inline const char *to_str(char *data, int dataLen, uint32_t v) {
    if (dataLen < 2)
        return "Buffer too small";
    data[0] = (char)('0' + v % 10);
    data[1] = 0;
    return NULL;
}

/* The issue's reproducer.  MUTANT 1: another value where the literal is returned;
 * MUTANT 2: another value where the null pointer is. */
uint16_t fmt(uint8_t *out, uint16_t size, uint32_t v) {
    if (out == NULL || size < 2u)
        return 0;
    memset(out, 0, size);
    out[0] = 'f';
    if (to_str((char *)out + 1, size - 2, v) != NULL)
#if MUTANT == 1
        return 1;
#else
        return 0;
#endif
#if MUTANT == 2
    return (uint16_t)(strlen((const char *)out) + 1);
#else
    return (uint16_t)strlen((const char *)out);
#endif
}

/* The same without library calls.  MUTANT 3 and 4: as 1 and 2. */
uint16_t fmt_plain(uint8_t *out, uint16_t size, uint32_t v) {
    if (out == NULL || size < 2u)
        return 0;
    out[0] = 'f';
    if (to_str((char *)out + 1, size - 2, v) != NULL)
#if MUTANT == 3
        return 1;
#else
        return 0;
#endif
#if MUTANT == 4
    return (uint16_t)(out[1] + 1);
#else
    return out[1];
#endif
}

/* The result kept in a variable, twice, and tested later: where the two calls are merged,
 * each is a choice between the literal's address and a null pointer.
 * MUTANT 5: the first test goes the other way. */
extern int ext(unsigned);
static inline const char *msg(unsigned n) {
    if (n < 2)
        return "too small";
    return NULL;
}
int kept(unsigned n) {
    const char *a = msg(n & 3);
    const char *b = msg(n >> 4 & 3);
#if MUTANT == 5
    if (a == NULL)
#else
    if (a != NULL)
#endif
        return 1;
    if (b != NULL)
        return 2;
    return ext(n);
}

/* MUTANT 6: as if the literal's address were null where `n < 5`. */
int chosen(unsigned n) {
    const char *a = n < 2 ? "too small" : NULL;
    const char *b = n < 5 ? "too small" : NULL;
    if (a)
        return 1;
#if MUTANT == 6
    return 2;
#else
    if (!b)
        return 2;
    return ext(n);
#endif
}
