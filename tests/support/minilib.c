/* A small C library for the tests' objects (see minilib.rs): each routine in a unit of its
 * own (`-DF_<name>`), so that a link takes only those the object calls.  Plain loops over
 * bytes, the shape of cverif's texts of these routines (src/library.rs), which their code is
 * verified against. */
typedef unsigned int size_t;
typedef unsigned int u32;
typedef unsigned char u8;

#if defined(F_memcpy)
void *memcpy(void *d, const void *s, size_t n) {
    u8 *p = d;
    const u8 *q = s;
    for (size_t i = 0; i != n; i++) p[i] = q[i];
    return d;
}
#elif defined(F_memmove)
void *memmove(void *d, const void *s, size_t n) {
    u8 *p = d;
    const u8 *q = s;
    if ((u32)p - (u32)q >= n) {
        for (size_t i = 0; i != n; i++) p[i] = q[i];
    } else {
        while (n) {
            n--;
            p[n] = q[n];
        }
    }
    return d;
}
#elif defined(F_memset)
void *memset(void *d, int c, size_t n) {
    u8 *p = d;
    for (size_t i = 0; i != n; i++) p[i] = (u8)c;
    return d;
}
#elif defined(F_memcmp)
int memcmp(const void *a, const void *b, size_t n) {
    const u8 *p = a, *q = b;
    for (; n; n--, p++, q++)
        if (*p != *q) return *p - *q;
    return 0;
}
#elif defined(F_memchr)
void *memchr(const void *s, int c, size_t n) {
    const u8 *p = s;
    for (; n; n--, p++)
        if (*p == (u8)c) return (void *)p;
    return 0;
}
#elif defined(F_strlen)
size_t strlen(const char *s) {
    size_t n = 0;
    while (s[n]) n++;
    return n;
}
#elif defined(F_strcpy)
char *strcpy(char *restrict d, const char *restrict s) {
    size_t i = 0;
    for (;;) {
        char c = s[i];
        d[i] = c;
        if (!c) break;
        i++;
    }
    return d;
}
#elif defined(F_strncpy)
char *strncpy(char *restrict d, const char *restrict s, size_t n) {
    size_t i = 0;
    for (; i != n && s[i]; i++) d[i] = s[i];
    for (; i != n; i++) d[i] = 0;
    return d;
}
#elif defined(F_strcat)
char *strcat(char *restrict d, const char *restrict s) {
    size_t i = 0, j = 0;
    while (d[i]) i++;
    for (;;) {
        char c = s[j];
        d[i + j] = c;
        if (!c) break;
        j++;
    }
    return d;
}
#elif defined(F_strncat)
char *strncat(char *restrict d, const char *restrict s, size_t n) {
    size_t i = 0, j = 0;
    while (d[i]) i++;
    for (; j != n && s[j]; j++) d[i + j] = s[j];
    d[i + j] = 0;
    return d;
}
#elif defined(F_strrchr)
char *strrchr(const char *s, int c) {
    const char *r = 0;
    for (;; s++) {
        if (*s == (char)c) r = s;
        if (!*s) return (char *)r;
    }
}
#elif defined(F_strnlen)
size_t strnlen(const char *s, size_t n) {
    size_t i = 0;
    while (i != n && s[i]) i++;
    return i;
}
#elif defined(F_strcmp)
int strcmp(const char *a, const char *b) {
    for (;; a++, b++) {
        u8 x = *a, y = *b;
        if (x != y || !x) return x - y;
    }
}
#elif defined(F_strncmp)
int strncmp(const char *a, const char *b, size_t n) {
    for (; n; n--, a++, b++) {
        u8 x = *a, y = *b;
        if (x != y || !x) return x - y;
    }
    return 0;
}
#elif defined(F_strchr)
char *strchr(const char *s, int c) {
    for (;; s++) {
        if (*s == (char)c) return (char *)s;
        if (!*s) return 0;
    }
}
#elif defined(F_bzero) || defined(F_explicit_bzero)
#if defined(F_bzero)
#define NAME bzero
#else
#define NAME explicit_bzero
#endif
void NAME(void *d, size_t n) {
    u8 *p = d;
    for (size_t i = 0; i != n; i++) p[i] = 0;
}
#elif defined(F___aeabi_memcpy) || defined(F___aeabi_memcpy4) || defined(F___aeabi_memcpy8)
#if defined(F___aeabi_memcpy)
#define NAME __aeabi_memcpy
#elif defined(F___aeabi_memcpy4)
#define NAME __aeabi_memcpy4
#else
#define NAME __aeabi_memcpy8
#endif
void NAME(void *restrict d, const void *restrict s, size_t n) {
    u8 *p = d;
    const u8 *q = s;
    for (size_t i = 0; i != n; i++) p[i] = q[i];
}
#elif defined(F___aeabi_memmove) || defined(F___aeabi_memmove4) || defined(F___aeabi_memmove8)
#if defined(F___aeabi_memmove)
#define NAME __aeabi_memmove
#elif defined(F___aeabi_memmove4)
#define NAME __aeabi_memmove4
#else
#define NAME __aeabi_memmove8
#endif
void NAME(void *d, const void *s, size_t n) {
    u8 *p = d;
    const u8 *q = s;
    if ((u32)p - (u32)q >= n) {
        for (size_t i = 0; i != n; i++) p[i] = q[i];
    } else {
        while (n) {
            n--;
            p[n] = q[n];
        }
    }
}
#elif defined(F___aeabi_memset) || defined(F___aeabi_memset4) || defined(F___aeabi_memset8)
#if defined(F___aeabi_memset)
#define NAME __aeabi_memset
#elif defined(F___aeabi_memset4)
#define NAME __aeabi_memset4
#else
#define NAME __aeabi_memset8
#endif
void NAME(void *d, size_t n, int c) {
    u8 *p = d;
    for (size_t i = 0; i != n; i++) p[i] = (u8)c;
}
#elif defined(F___aeabi_memclr) || defined(F___aeabi_memclr4) || defined(F___aeabi_memclr8)
#if defined(F___aeabi_memclr)
#define NAME __aeabi_memclr
#elif defined(F___aeabi_memclr4)
#define NAME __aeabi_memclr4
#else
#define NAME __aeabi_memclr8
#endif
void NAME(void *d, size_t n) {
    u8 *p = d;
    for (size_t i = 0; i != n; i++) p[i] = 0;
}
#endif
