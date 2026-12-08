/* The program's own memory routines, word at a time where the blocks are aligned (as
 * MicroPython's shared/libc/string0.c).  MUTANT 1: memcpy also stores past the block;
 * 2: memcpy copies one byte too few for a length of 7; 3: memset fills a byte too many. */
typedef unsigned int size_t;
typedef unsigned int uintptr_t;
typedef unsigned int uint32_t;
typedef unsigned short uint16_t;
typedef unsigned char uint8_t;

void *memcpy(void *dst, const void *src, size_t n) {
    if (!(((uintptr_t)dst) & 3) && !(((uintptr_t)src) & 3)) {
        uint32_t *d = dst;
        const uint32_t *s = src;
        for (size_t i = (n >> 2); i; i--) {
            *d++ = *s++;
        }
        if (n & 2) {
            *(uint16_t *)d = *(const uint16_t *)s;
            d = (uint32_t *)((uint16_t *)d + 1);
            s = (const uint32_t *)((const uint16_t *)s + 1);
        }
#if MUTANT == 2
        if ((n & 1) && n != 7) {
#else
        if (n & 1) {
#endif
            *((uint8_t *)d) = *((const uint8_t *)s);
        }
    } else {
        uint8_t *d = dst;
        const uint8_t *s = src;
        for (; n; n--) {
            *d++ = *s++;
        }
#if MUTANT == 1
        *d = 0;
#endif
    }
    return dst;
}

void *memmove(void *dest, const void *src, size_t n) {
    if (src < dest && (uint8_t *)dest < (const uint8_t *)src + n) {
        uint8_t *d = (uint8_t *)dest + n - 1;
        const uint8_t *s = (const uint8_t *)src + n - 1;
        for (; n > 0; n--) {
            *d-- = *s--;
        }
        return dest;
    } else {
        return memcpy(dest, src, n);
    }
}

void *memset(void *s, int c, size_t n) {
    if (c == 0 && ((uintptr_t)s & 3) == 0) {
        uint32_t *s32 = s;
        for (size_t i = n >> 2; i > 0; i--) {
            *s32++ = 0;
        }
        if (n & 2) {
            *((uint16_t *)s32) = 0;
            s32 = (uint32_t *)((uint16_t *)s32 + 1);
        }
        if (n & 1) {
            *((uint8_t *)s32) = 0;
        }
    } else {
        uint8_t *s2 = s;
#if MUTANT == 3
        for (n++; n > 0; n--) {
#else
        for (; n > 0; n--) {
#endif
            *s2++ = c;
        }
    }
    return s;
}
