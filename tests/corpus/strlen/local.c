/* The length of a string built in a local array, of which the bytes after the terminator
   are never stored, and a call that is given the array after it: GCC computes the length
   (see `lead.c`) and leaves those bytes as they are.  They are indeterminate, before the
   call of `strlen` the source makes and after it: no callee may rely on them, and the code
   need not hold anything there.  Every byte the source stored is what the callee is given.
   SRC selects sources the code of `local.S` is not the code of. */
typedef unsigned int uint32_t;
typedef unsigned int size_t;
size_t strlen(const char *);
int memcmp(const void *, const void *, size_t);
void use(char *);
void use2(char *, size_t);

#ifndef SRC
#define SRC 0
#endif

/* The length returned after the call. */
size_t l_len(uint32_t v) {
  char b[8];
  b[0] = 'f';
  b[1] = (char)('0' + v % 10);
  b[2] = 0;
#if SRC == 1
  b[3] = 1; /* a byte the code does not store */
#endif
  size_t n = strlen(b);
  use(b);
  return n;
}

/* The length passed with the array. */
void l_pass(uint32_t v) {
  char b[8];
  b[0] = 'f';
  b[1] = (char)('0' + (v & 7));
  b[2] = 0;
  use2(b, strlen(b));
}

/* Two calls given the array. */
size_t l_two(uint32_t v) {
  char b[8];
  b[0] = 'f';
  b[1] = (char)('0' + v % 10);
  b[2] = 0;
  size_t n = strlen(b);
  use(b);
  use(b);
  return n;
}

/* One of the bytes stored after the length is taken. */
size_t l_later(uint32_t v) {
  char b[8];
  b[0] = 'f';
  b[1] = 'g';
  b[2] = 0;
  size_t n = strlen(b);
#if SRC == 2
  b[5] = (char)(v + 1);
#else
  b[5] = (char)v;
#endif
  use(b);
  return n;
}

/* Another function that only reads: the comparison is computed, the call left out. */
int l_cmp(void) {
  char b[8];
  b[0] = 'o';
  b[1] = 'k';
  b[2] = 0;
  int r = memcmp(b, "ok", 3);
  use(b);
  return r;
}

/* The first byte may be null: the call of `strlen` is kept. */
size_t l_kept(const char *s) {
  char b[8];
  b[0] = s[0];
  b[1] = 0;
  size_t n = strlen(b);
  use(b);
  return n;
}
