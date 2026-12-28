/* Allocation functions of the program's own whose code shows what they return (issue
 * #261): nothing of the library's is needed for their callers, see `alloc_align.rs`. */
typedef __SIZE_TYPE__ size_t;
void *memset(void *, int, size_t);

static unsigned char heap[256] __attribute__((aligned(8)));
static size_t used;
void *malloc(size_t n) {
  void *p = &heap[used];
  used += (n + 7) & ~7u;
  return p;
}

/* A byte of a new block: no alignment is needed. */
void *get(void) {
  char *p = malloc(8);
  p[0] = 1;
  return p;
}

/* A `calloc` that returns one block, aligned on 8 bytes: a doubleword store into it is
 * aligned by what the definition returns. */
static unsigned char one[8] __attribute__((aligned(8)));
void *calloc(size_t n, size_t m) {
  (void)n;
  (void)m;
  return one;
}

void *fixed(void) {
  void *p = calloc(1, 8);
  if (!p) {
    return 0;
  }
  memset(p, 0xff, 8);
  return p;
}
