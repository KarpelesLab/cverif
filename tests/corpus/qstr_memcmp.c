/* The program's own memcmp, as MicroPython's shared/libc/string0.c has it (another unit than
 * its callers'). */
typedef unsigned int size_t;
typedef unsigned char uint8_t;

#ifdef WRITING_MEMCMP
int memcmp_calls;
#endif

int memcmp(const void *s1, const void *s2, size_t n) {
    const uint8_t *s1_8 = s1;
    const uint8_t *s2_8 = s2;
#ifdef WRITING_MEMCMP
    memcmp_calls++;
#endif
    while (n--) {
        char c1 = *s1_8++;
        char c2 = *s2_8++;
        if (c1 < c2) {
            return -1;
        } else if (c1 > c2) {
            return 1;
        }
    }
    return 0;
}
