/* Issue #77: a store into an object, then a memcpy or memset into another part of it (or
   into another object), then a read of the stored bytes.  The copy writes [dst, dst + n)
   only: a byte it cannot reach keeps the value stored, which the compiler keeps in a
   register.  A byte it may reach is read again.

   Mutants: 1-4 return the value the byte held before the store, or 0 (a binary that loses
   the store); 5-8 keep the stored value across a copy that may overwrite it. */
typedef unsigned int size_t;
typedef unsigned char uint8_t;
void *memcpy(void *, const void *, size_t);
void *memset(void *, int, size_t);

/* The copy starts above the stored byte. */
uint8_t cp_above(uint8_t **pp, const char *src, size_t n) {
  uint8_t *p = *pp;
#if MUTANT == 1
  uint8_t old = p[0];
  p[0] = 5;
  memcpy(p + 3, src, n);
  return old;
#else
  p[0] = 5;
  memcpy(p + 3, src, n);
  return p[0];
#endif
}

/* Into another object: the pointer itself. */
uint8_t cp_other(uint8_t **pp, const char *src, size_t n) {
  uint8_t *p = *pp;
  p[0] = 5;
  memcpy(pp, src, n);
  return p[0];
}

uint8_t set_above(uint8_t **pp, int c, size_t n) {
  uint8_t *p = *pp;
#if MUTANT == 2
  p[0] = 5;
  memset(p + 3, c, n);
  return 0;
#else
  p[0] = 5;
  memset(p + 3, c, n);
  return p[0];
#endif
}

/* A header filled in before its payload is copied after it (KeepKey's
   webusb_control_vendor_request). */
struct url {
  uint8_t len;
  uint8_t type;
  uint8_t scheme;
  char url[];
};

unsigned hdr(struct url *u, const char *s, size_t n, unsigned max) {
#if MUTANT == 3
  uint8_t old = u->len;
#endif
  u->len = 3 + n;
  u->type = 3;
  u->scheme = 1;
  memcpy(&u->url, s, n);
#if MUTANT == 3
  return old < max ? old : max;
#elif MUTANT == 4
  return 0;
#else
  return u->len < max ? u->len : max;
#endif
}

/* The copy may overwrite the stored byte (it starts at it, below it, or anywhere): read
   again after it. */
uint8_t cp_at(uint8_t *p, const char *src, size_t n) {
  p[3] = 5;
  memcpy(p + 3, src, n);
#if MUTANT == 5
  return 5;
#else
  return p[3];
#endif
}

uint8_t cp_below(uint8_t *p, const char *src, size_t n) {
  p[3] = 5;
  memcpy(p + 1, src, n);
#if MUTANT == 6
  return 5;
#else
  return p[3];
#endif
}

uint8_t cp_anywhere(uint8_t *p, uint8_t *q, const char *src, size_t n) {
  p[0] = 5;
  memcpy(q, src, n);
#if MUTANT == 7
  return 5;
#else
  return p[0];
#endif
}

uint8_t set_below(uint8_t *p, int c, size_t n) {
  p[3] = 5;
  memset(p, c, n);
#if MUTANT == 8
  return 5;
#else
  return p[3];
#endif
}

/* A copy of a constant length that ends just below the stored byte, and one that covers
   it: overwritten, the byte is the copy's. */
uint8_t cp_fixed(uint8_t *p, const char *src) {
  p[4] = 5;
  memcpy(p, src, 4);
  return p[4];
}

uint8_t cp_covers(uint8_t *p, const char *src) {
  p[2] = 5;
  memcpy(p, src, 4);
#if MUTANT == 9
  return 5;
#else
  return p[2];
#endif
}

/* A word stored, then a copy over its upper half: the low byte is the word's.  10: the binary
   returns another byte of it. */
uint8_t cp_word(unsigned *w, unsigned x, const char *src, size_t n) {
  uint8_t *p = (uint8_t *)w;
  *w = x;
  memcpy(p + 2, src, n);
#if MUTANT == 10
  return x >> 8;
#else
  return p[0];
#endif
}
