/* Callers of the compiler_builtins memory routines in rust_thunks.S,
 * rust_memcpy.S and words.S. Only the marks vary between runs. */
typedef unsigned int size_t;
void *memset(void *, int, size_t);
void *memcpy(void *restrict, const void *restrict, size_t);
void __aeabi_memclr4(void *, size_t);
void __aeabi_memcpy4(void *, const void *, size_t);

unsigned leaf(unsigned x) { return x + 1; }
void fill(void *p, int c, size_t n) { memset(p, c, n); }
void fill_secret(void *p, int c, size_t n) { memset(p, c, n); }
void copy(void *restrict d, const void *restrict s, size_t n) { memcpy(d, s, n); }

unsigned src[4], dst[4];
void clear_words(void) { __aeabi_memclr4(dst, sizeof dst); }
void copy_words(void) { __aeabi_memcpy4(dst, src, sizeof dst); }
void clear_odd(void) { __aeabi_memclr4((char *)dst + 1, 8); }

void _start(void) { for (;;); }
