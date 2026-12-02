/* A program that brings its own memcpy, memmove and memset, as firmware without a C
 * library does.  Unless it is built with -ffreestanding, the compiler still gives calls to
 * these names the meaning the C library gives them: clang at -Oz calls __aeabi_memcpy
 * where the source calls memcpy, expands a small copy into loads and stores, and relies on
 * memcpy returning its first argument.  What the program's own definition does with
 * overlapping blocks is irrelevant to its callers.
 *
 * MUTANT n makes the binary differ from the source built without it. */

typedef unsigned int size_t;
typedef unsigned char u8;

/* GCC would otherwise recognise the loops below and replace each by a call to the very
 * function it is in. */
#if defined(__GNUC__) && !defined(__clang__)
#define OWN_LOOP __attribute__((optimize("no-tree-loop-distribute-patterns")))
#else
#define OWN_LOOP
#endif

OWN_LOOP void *memcpy(void *dst, const void *src, size_t n) {
    u8 *d = dst;
    const u8 *s = src;
    for (; n; n--) {
        *d++ = *s++;
    }
    return dst;
}

OWN_LOOP void *memset(void *dst, int c, size_t n) {
    u8 *d = dst;
    for (; n; n--) {
        *d++ = (u8)c;
    }
    return dst;
}

void *checked_copy(void *dst, const void *src, size_t len, size_t room) {
    if (len > room) {
        return 0;
    }
#if MUTANT == 1
    return memcpy(dst, src, len + 1);
#else
    return memcpy(dst, src, len);
#endif
}

struct packet {
    u8 head[4];
    u8 body[12];
};

void fill_packet(struct packet *p, const u8 *body) {
#if MUTANT == 2
    memset(p->head, 0, 3);
#else
    memset(p->head, 0, 4);
#endif
    memcpy(p->body, body, 12);
}

void *clear(void *dst, size_t n) {
#if MUTANT == 3
    return memset(dst, 1, n);
#else
    return memset(dst, 0, n);
#endif
}
