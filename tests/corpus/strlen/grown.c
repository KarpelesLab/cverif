/* The length of a string taken again after the function appended to it (issue #238): GCC
   returns the first length plus one for `n = strlen(p); p[n] = 'x'; p[n + 1] = 0; return
   strlen(p);` and makes one call.  The bytes the first call counted are not null, and
   nothing stored to them since, so the string is that much longer.  Where something may
   have (a store through another pointer, a store below the end, a call, a store to a local
   the string may be in) or the bytes appended do not give the length (a character that may
   be null, no terminator), GCC calls `strlen` again; it does for two characters stored one
   by one and for a string in an array as well.  SRC selects sources the code of `grown.S`
   is not the code of. */
typedef unsigned int size_t;
size_t strlen(const char *);
void *memcpy(void *, const void *, size_t);
char *strcpy(char *, const char *);
void other(void);
void use2(char *, size_t);
char *get(char *);
void init(int *);

#ifndef SRC
#define SRC 0
#endif

/* One character appended. */
size_t a_one(char *p) {
  size_t n = strlen(p);
  p[n] = 'x';
#if SRC == 1
  p[n + 1] = 'y';
  p[n + 2] = 0;
#else
  p[n + 1] = 0;
#endif
  return strlen(p);
}

/* The same through a pointer to the end. */
size_t a_ptr(char *p) {
  char *e = p + strlen(p);
  e[0] = 'x';
  e[1] = 0;
  return strlen(p);
}

/* The terminator stored again: the same length. */
size_t a_cut(char *p) {
  size_t n = strlen(p);
  p[n] = 0;
  return strlen(p);
}

/* Appended on one path only. */
size_t a_cond(char *p, int c) {
  size_t n = strlen(p);
  if (c) {
    p[n] = 'x';
    p[n + 1] = 0;
  }
#if SRC == 2
  return strlen(p) + 1;
#else
  return strlen(p);
#endif
}

/* Twice: the second length is the first one's again. */
size_t a_twice(char *p) {
  size_t n = strlen(p);
  p[n] = 'x';
  p[n + 1] = 0;
  n = strlen(p);
  p[n] = 'y';
  p[n + 1] = 0;
  return strlen(p);
}

/* The characters copied to the end, with their terminator. */
size_t a_cpy(char *p) {
  size_t n = strlen(p);
  memcpy(p + n, "xy", 3);
  return strlen(p);
}

size_t a_str(char *p) {
  size_t n = strlen(p);
  strcpy(p + n, "xy");
  return strlen(p);
}

/* Next to a local that a callee was given: the string of a parameter is not in it. */
size_t a_beside(char *p) {
  int x;
  init(&x);
  size_t n = strlen(p);
  p[n] = 'x';
  p[n + 1] = 0;
  return strlen(p) + x;
}

/* A string that may be in a local a callee was given, which nothing else stores to. */
size_t a_within(void) {
  char b[8];
  b[0] = 'a';
  b[1] = 0;
  char *p = get(b);
  size_t n = strlen(p);
  p[n] = 'x';
  p[n + 1] = 0;
  return strlen(p);
}

/* A string in a local array. */
void a_local(const char *s) {
  char b[16];
  b[0] = s[0];
  b[1] = s[1];
  b[2] = 0;
  size_t n = strlen(b);
  b[n] = '/';
  b[n + 1] = 0;
  use2(b, strlen(b));
}

/* Two characters stored one by one: GCC calls again (the length is two more all the same). */
size_t a_two(char *p) {
  size_t n = strlen(p);
  p[n] = 'x';
  p[n + 1] = 'y';
  p[n + 2] = 0;
  return strlen(p);
}

/* A character that may be null. */
size_t a_var(char *p, char c) {
  size_t n = strlen(p);
  p[n] = c;
  p[n + 1] = 0;
  return strlen(p);
}

/* No terminator stored. */
size_t a_open(char *p) {
  size_t n = strlen(p);
  p[n] = 'x';
  return strlen(p);
}

/* A store through another pointer, before the bytes appended and after them. */
size_t a_alias(char *p, char *q) {
  size_t n = strlen(p);
  *q = 0;
  p[n] = 'x';
  p[n + 1] = 0;
  return strlen(p);
}

size_t a_after(char *p, char *q) {
  size_t n = strlen(p);
  p[n] = 'x';
  p[n + 1] = 0;
  *q = 0;
  return strlen(p);
}

/* A call that may write the string. */
size_t a_call(char *p) {
  size_t n = strlen(p);
  p[n] = 'x';
  p[n + 1] = 0;
  other();
  return strlen(p);
}

/* A store below the end. */
size_t a_below(char *p) {
  size_t n = strlen(p);
  p[n] = 'x';
  p[n + 1] = 0;
  p[1] = 0;
  return strlen(p);
}

/* A store to a local the string may be in (`get` may return its argument): the string may
   be shorter than it was. */
int a_reach(void) {
  char b[8];
  b[0] = 'a';
  b[1] = 0;
  char *p = get(b);
  size_t n = strlen(p);
  p[n] = 'x';
  p[n + 1] = 0;
  b[0] = 0;
  return strlen(p) >= n;
}

/* A store through a volatile lvalue. */
size_t a_vol(char *p, volatile char *q) {
  size_t n = strlen(p);
  p[n] = 'x';
  p[n + 1] = 0;
  *q = 0;
  return strlen(p);
}

/* The length of another string. */
size_t a_other(char *p, const char *q) {
  size_t n = strlen(q);
  p[n] = 'x';
  p[n + 1] = 0;
  return strlen(p);
}
