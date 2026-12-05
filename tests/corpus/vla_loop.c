/* Objects of run-time size on the stack filled in a loop and used after it: the loop is
 * proved by induction with the object live at its head. */
typedef unsigned int u32;
typedef unsigned char u8;

void *memcpy(void *, const void *, u32);

extern u32 take(const u8 *p, u32 n);
extern u32 len_of(u32 i);
extern const u8 *data_of(u32 i);

/* A variable-length array filled in a loop, then handed to a callee. */
u32 vl_fill(u32 n, u8 x) {
    u8 a[n];
#if MUTANT == 1
    for (u32 i = 0; i + 1 < n; i++) /* the last element is left unwritten */
#elif MUTANT == 2
    for (u32 i = 0; i < n + 16; i++) /* stores run past the array */
#else
    for (u32 i = 0; i < n; i++)
#endif
#if MUTANT == 7
        a[i] = x + i + (i == 300); /* wrong only far into the loop */
#else
        a[i] = x + i;
#endif
    return take(a, n);
}

/* An alloca block filled in a loop, then read back. */
u32 al_fill_read(u32 n, u32 x) {
#if MUTANT == 3
    u32 *p = __builtin_alloca(16); /* a block of the wrong size */
#else
    u32 *p = __builtin_alloca(n * sizeof(u32) + 4);
#endif
    for (u32 i = 0; i <= n; i++)
#if MUTANT == 4
        p[i] = x ^ (i + 1); /* the wrong value, in every element */
#elif MUTANT == 8
        p[i == 300 ? 0 : i] = x ^ i; /* wrong only far into the loop */
#else
        p[i] = x ^ i;
#endif
    return p[0] + p[n];
}

/* Pieces joined with dots in a block whose size a first loop computed (the shape of
 * MicroPython's do_import_name). */
u32 al_join(u32 n) {
    u32 len = n - 1;
    for (u32 i = 0; i < n; i++)
        len += len_of(i);
#if MUTANT == 5
    char *q = __builtin_alloca(len / 2 + 1); /* too short */
#else
    char *q = __builtin_alloca(len);
#endif
    char *d = q;
    for (u32 i = 0; i < n; i++) {
        if (i > 0)
#if MUTANT == 6
            *d = '.'; /* the separator is overwritten by the next piece */
#else
            *d++ = '.';
#endif
        u32 l = len_of(i);
#if MUTANT == 9
        memcpy(d, data_of(i == 300 ? 0 : i), l); /* wrong only far into the loop */
#else
        memcpy(d, data_of(i), l);
#endif
        d += l;
    }
    return take((const u8 *)q, len);
}
