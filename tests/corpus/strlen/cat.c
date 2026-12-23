/* `strcat` to a string the function stored itself (issue #238): GCC knows where the string
   ends and calls `strcpy` with that end for a destination, `strcpy(p + 2, s)` for
   `strcpy(p, "ab"); strcat(p, s);`, and leaves out the store of the terminator the call
   overwrites.  Where the result of `strcat` is used, or the string at the destination is
   not known (nothing stored, a byte that may be null, another pointer, a store through
   another pointer or a call since, a string stored on one way only), it calls `strcat`.
   SRC selects sources the code of `cat.S` is not the code of. */
typedef unsigned int size_t;
typedef unsigned int uint32_t;
size_t strlen(const char *);
char *strcpy(char *, const char *);
char *strcat(char *, const char *);
void *memcpy(void *, const void *, size_t);
void use(char *);
void other(void);
extern char g[32];

#ifndef SRC
#define SRC 0
#endif

/* The string copied from a literal. */
void c_plain(char *p, const char *s) {
#if SRC == 1
  strcpy(p, "abc");
#else
  strcpy(p, "ab");
#endif
  strcat(p, s);
}

/* Stored byte by byte. */
void c_stores(char *p, const char *s) {
  p[0] = 'a';
  p[1] = 'b';
  p[2] = 'c';
  p[3] = 0;
  strcat(p, s);
}

/* A character that is not a constant, and cannot be null. */
void c_digit(char *p, const char *s, uint32_t v) {
  p[0] = 'f';
#if SRC == 3
  p[1] = (char)(v % 10);
#else
  p[1] = (char)('0' + v % 10);
#endif
  p[2] = 0;
  strcat(p, s);
}

/* The empty string: `strcat` is `strcpy`. */
void c_empty(char *p, const char *s) {
  p[0] = 0;
  strcat(p, s);
}

/* A byte stored beyond the terminator: the callee is given it (it stays where the string
   appended is empty). */
void c_beyond(char *p, const char *s) {
  p[0] = 'a';
  p[1] = 0;
  p[2] = 'z';
  strcat(p, s);
}

/* In a local array, and in a global one. */
void c_local(const char *s) {
  char b[32];
  strcpy(b, "ab");
  strcat(b, s);
  use(b);
}

void c_glob(const char *s) {
  strcpy(g, "ab");
  strcat(g, s);
}

/* Twice: the end is not known the second time. */
void c_twice(char *p, const char *s, const char *t) {
  strcpy(p, "ab");
  strcat(p, s);
  strcat(p, t);
}

/* The length taken afterwards. */
size_t c_len(char *p, const char *s) {
  strcpy(p, "ab");
  strcat(p, s);
  return strlen(p);
}

/* The result used: GCC calls `strcat`. */
char *c_ret(char *p, const char *s) {
  strcpy(p, "ab");
  return strcat(p, s);
}

/* Nothing known of the string at the destination. */
void c_unknown(char *p, const char *s) {
  strcat(p, s);
}

/* A byte that may be null: the string may end there. */
void c_maybe(char *p, const char *s, char c) {
  p[0] = 'a';
  p[1] = 'b';
  p[2] = c;
  p[3] = 0;
  strcat(p, s);
}

/* A long literal, which GCC copies with a call: of `memcpy` without the terminator at
   -O2, then `strcpy` to the end; of `strcpy` at -Os, then `strcat` (`c_kept` has that code
   in `cat.S`). */
void c_long(char *p, const char *s) {
  strcpy(p, "a string literal of some length, more than the compiler stores inline");
  strcat(p, s);
}

void c_kept(char *p, const char *s) {
  strcpy(p, "a string literal of some length, more than the compiler stores inline");
  strcat(p, s);
}

/* A store through another pointer, and a call, between the string and `strcat`: either may
   have changed the string. */
void c_alias(char *p, char *q, const char *s) {
  strcpy(p, "ab");
  *q = 0;
  strcat(p, s);
}

void c_call(char *p, const char *s) {
  strcpy(p, "ab");
  other();
  strcat(p, s);
}

/* The string stored on one way only. */
void c_way(const char *s, int c) {
  char b[8];
  if (c) {
    b[0] = 'a';
    b[1] = 0;
  }
  strcat(b, s);
  use(b);
}

/* The string stored through another pointer. */
void c_other(char *p, char *q, const char *s) {
  strcpy(p, "ab");
#if SRC == 2
  strcat(p, s);
#else
  strcat(q, s);
#endif
}
