/* Callers that give secrets to the memory routines of nano_bzero.S, rust_thunks.S and
 * rust_memcpy.S (#180): a wipe through `explicit_bzero`, as trezor-crypto's `memzero`, the
 * initialiser of a hash context that wipes its buffer, a fill with a secret value and a
 * copy of secret bytes.  The marks are given by the test. */
typedef unsigned int size_t;
void explicit_bzero(void *, size_t);
void *memset(void *, int, size_t);
void *memcpy(void *restrict, const void *restrict, size_t);

struct hash {
    unsigned state[8];
    unsigned long long bitcount;
    unsigned char buffer[64];
};

__attribute__((noinline)) void memzero(void *const pnt, const size_t len) { explicit_bzero(pnt, len); }
void hash_init(struct hash *h) {
    for (int i = 0; i < 8; i++)
        h->state[i] = 0x6a09e667u + i;
    memzero(h->buffer, sizeof h->buffer);
    h->bitcount = 0;
}
void fill_secret(void *p, int c, size_t n) { memset(p, c, n); }
#ifdef COPY
void copy_secret(void *restrict d, const void *restrict s, size_t n) { memcpy(d, s, n); }
#endif

void _start(void) { for (;;); }
