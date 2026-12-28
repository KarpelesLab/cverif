/* What the alignment of a new block does not give (issue #261): see `more.S`, the code
 * these functions are compared with, and `alloc_align.rs`. */
typedef __SIZE_TYPE__ size_t;
void *malloc(size_t);
void *calloc(size_t, size_t);
void *realloc(void *, size_t);
void *aligned_alloc(size_t, size_t);
void *memset(void *, int, size_t);
void keep(void *);
void *other(void);

/* Eight bytes cleared from the third byte of the block on: not at a multiple of 4. */
void *odd(void) {
  char *p = malloc(16);
  if (!p) {
    return 0;
  }
  memset(p + 2, 0, 8);
  return p;
}

/* The block cleared where there is one: the code stores before it tests. */
void *early(void) {
  char *p = malloc(8);
  if (!p) {
    return 0;
  }
  memset(p, 0, 8);
  return p;
}

/* A block aligned on 4 as asked: its address may be 4 more than a multiple of 8. */
unsigned a4(void) {
  void *p = aligned_alloc(4, 8);
  if (!p) {
    return 9;
  }
  keep(p);
  return (unsigned)p & 7;
}

/* A block of a size not known, which may be of one byte. */
void *sized(size_t n) {
  char *p = malloc(n);
  if (!p) {
    return 0;
  }
  memset(p, 0, 8);
  return p;
}

/* What another function returned is cleared, not the new block. */
void *foreign(void) {
  char *p = malloc(8);
  char *q = other();
  if (!p || !q) {
    return 0;
  }
  memset(q, 0, 8);
  return p;
}

/* No type has a fundamental alignment of 16. */
unsigned a16(void) {
  void *p = malloc(64);
  if (!p) {
    return 9;
  }
  keep(p);
  return (unsigned)p & 15;
}

/* Two bytes, as one element of two: a multiple of 2. */
unsigned c2(void) {
  void *p = calloc(1, 2);
  if (!p) {
    return 9;
  }
  keep(p);
  return (unsigned)p & 3;
}

/* Two bytes again: the size is the second argument of `realloc`. */
unsigned r2(void *old) {
  void *p = realloc(old, 2);
  if (!p) {
    return 9;
  }
  keep(p);
  return (unsigned)p & 3;
}

/* A size known to be 8 or more where the block is asked for. */
void *atleast(size_t n) {
  if (n < 8) {
    return 0;
  }
  char *p = malloc(n);
  if (!p) {
    return 0;
  }
  memset(p, 0, 8);
  return p;
}
