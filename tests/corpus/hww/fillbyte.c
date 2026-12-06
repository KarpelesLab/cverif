/* memset, memchr, strchr and strrchr use only the byte their int argument converts to
   (C11 7.24.6.1, 7.24.5.1, 7.24.5.2, 7.24.5.5; GitHub issue #43): clang passes memset
   `(unsigned char)c` and GCC and clang pass `memset(p, 0x100, n)` as a fill of zero.  Built
   with -DMUTANT=n, the binary of the function named at n passes another byte; the source
   stays as below. */
typedef unsigned int size_t;
typedef unsigned char uint8_t;
void *memset(void *, int, size_t);
void *memchr(const void *, int, size_t);
char *strchr(const char *, int);
char *strrchr(const char *, int);

uint8_t g_buf[64];

#if MUTANT
#define M(n, good, bad) (MUTANT == n ? (bad) : (good))
#else
#define M(n, good, bad) (good)
#endif

/* 1: another byte. */
void set_int(int v, unsigned n) { memset(g_buf, M(1, v, v + 1), n); }

/* 2: a fill of one. */
void set_big(unsigned n) { memset(g_buf, M(2, 0x100, 0x101), n); }

/* 3: 0x7f. */
void set_neg(unsigned n) { memset(g_buf, M(3, -1, 0x7f), n); }

/* 4: another byte (the high bits are the same). */
void set_plus(int v, unsigned n) { memset(g_buf, M(4, v + 0x300, v + 0x301), n); }

void set_const(void) { memset(g_buf, 0x1ab, 40); }

/* 5: the fill read back: another byte. */
int set_then_read(int v, unsigned n) {
  memset(g_buf, M(5, v, v ^ 0x80), n & 15);
  return g_buf[1];
}

/* 6: a short fill expanded inline, of another byte. */
void set_short(int v) { memset(g_buf, M(6, v | 0x200, v | 0x201), 8); }

/* 7: memchr of another byte. */
void *chr_plus(const void *p, int c, size_t n) { return memchr(p, M(7, c + 0x100, c + 1), n); }

/* 8: strchr of another byte. */
char *sc_plus(const char *s, int c) { return strchr(s, M(8, c | 0x100, c | 0x80)); }

/* 9: strrchr of another byte. */
char *src_big(const char *s) { return strrchr(s, M(9, 0x141, 0x142)); }
