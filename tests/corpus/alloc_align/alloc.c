/* The alignment of what the C library's allocation functions return (issue #261).
 *
 * Each function writes or tests the new block in a way that tells the compiler nothing of
 * its alignment by itself (`memset`, `memcpy`, the low bits of the address): code that
 * needs the block aligned (a doubleword store, a test computed as a constant) has it from
 * what the library promises of the function alone (C11 7.22.3), which a compiler may rely
 * on where the call is one of its built-in. */
typedef __SIZE_TYPE__ size_t;
void *malloc(size_t);
void *calloc(size_t, size_t);
void *realloc(void *, size_t);
void *aligned_alloc(size_t, size_t);
void *memset(void *, int, size_t);
void *memcpy(void *, const void *, size_t);
_Noreturn void fail(const char *);
void keep(void *);

typedef struct {
  void *a;
  void *b;
} data_t;

/* The function of the issue: a new block of eight bytes, cleared. */
data_t *make(void) {
  data_t *d = malloc(sizeof(data_t));
  if (!d) {
    fail("malloc");
  }
  memset(d, 0, sizeof(data_t));
  return d;
}

/* The same of `calloc`, filled with ones. */
void *ones(void) {
  void *p = calloc(2, 4);
  if (!p) {
    return 0;
  }
  memset(p, 0xff, 8);
  return p;
}

/* A block made larger, its second half cleared. */
void *grown(void *old) {
  char *p = realloc(old, 16);
  if (!p) {
    return 0;
  }
  memset(p + 8, 0, 8);
  return p;
}

/* A block of an alignment asked for. */
void *aligned(void) {
  void *p = aligned_alloc(8, 8);
  if (!p) {
    return 0;
  }
  memset(p, 0, 8);
  return p;
}

/* The low bits of the address of a block of eight bytes are zero. */
unsigned low8(void) {
  void *p = malloc(8);
  if (!p) {
    return 9;
  }
  keep(p);
  return (unsigned)p & 7;
}

/* Those of a block of four bytes: the library's functions promise an alignment for the
 * types that fit in the block (as C23 has it; C11 for every type), four here.  GCC takes
 * eight for any size. */
unsigned low4(void) {
  void *p = malloc(4);
  if (!p) {
    return 9;
  }
  keep(p);
  return (unsigned)p & 7;
}

/* No allocation: the bytes a pointer to characters points to are aligned for nothing.
 * MUTANT builds the binary from stores through a pointer to a structure, which are. */
#if MUTANT
void clear(data_t *p) {
  p->a = 0;
  p->b = 0;
}
#else
void clear(char *p) { memset(p, 0, 8); }
#endif
