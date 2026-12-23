/* The bounded length of a string whose first bytes the function stored itself: GCC computes
   `strnlen(p, n)` from the stores before the call as it does `strlen(p)` (see `lead.c`),
   the least of the length they give and `n`.  SRC selects sources the code of `nlen.S` is
   not the code of. */
typedef unsigned int uint32_t;
typedef unsigned int size_t;
size_t strnlen(const char *, size_t);
char *strcpy(char *, const char *);

#ifndef SRC
#define SRC 0
#endif

/* A bound below the bytes stored: the bound. */
size_t n_below(char *out) {
  out[0] = 'f';
  out[1] = 'g';
  out[2] = 'h';
#if SRC == 1
  return strnlen(out, 3);
#else
  return strnlen(out, 2);
#endif
}

/* A bound above the terminator stored: the length. */
size_t n_term(char *out, uint32_t v) {
  out[0] = 'f';
  out[1] = (char)('0' + (v & 7));
  out[2] = 0;
  return strnlen(out, 8);
}

/* A bound that is the number of bytes stored, none of them null. */
size_t n_equal(char *out) {
  out[0] = 'f';
  out[1] = 'g';
  out[2] = 'h';
  return strnlen(out, 3);
}

/* A bound above the bytes stored, and no terminator: 3, 4 or 5. */
size_t n_open(char *out) {
  out[0] = 'f';
  out[1] = 'g';
  out[2] = 'h';
  return strnlen(out, 5);
}

/* A second byte that may be null: 1 or 2. */
size_t n_maybe(char *out, uint32_t v) {
  out[0] = 'f';
  out[1] = (char)v;
  out[2] = 'h';
  return strnlen(out, 2);
}

/* A comparison with the bound the stores give. */
int n_cmp(char *out) {
  out[0] = 'f';
  out[1] = 'g';
#if SRC == 2
  return strnlen(out, 5) < 3;
#else
  return strnlen(out, 5) < 2;
#endif
}

/* A bound that is not a constant: the least of it and the length. */
size_t n_var(char *out, size_t n) {
  out[0] = 'f';
  out[1] = 'g';
  out[2] = 0;
  return strnlen(out, n);
}

/* A bound that is not a constant, above the length on this path. */
size_t n_above(char *out, size_t n) {
  out[0] = 'f';
  out[1] = 'g';
  out[2] = 0;
  if (n < 3) return 9;
  return strnlen(out, n);
}

/* A copied string constant, longer than the bound. */
size_t n_copied(char *out) {
  strcpy(out, "abcdef");
  return strnlen(out, 4);
}

/* The length used with the bound the stores give: the test cannot fail, and GCC drops it
   and keeps the call. */
int n_bound(char *out, uint32_t v) {
  out[0] = 'f';
  out[1] = (char)('0' + (v & 7));
  size_t n = strnlen(out, 6);
#if SRC == 3
  if (n < 3) return -1;
#else
  if (n < 2) return -1;
#endif
  return (int)n;
}
