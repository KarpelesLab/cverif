/* `strcat` of a string literal to a string whose length the function does not know (issue
   #238): the compiler of a hosted program calls `strlen` for the end of the string and
   stores the characters of the literal there, a copy by `memcpy` for a long one, and knows
   the length of the string from then on (`strlen(p)` after `strcat(p, "xy")` is the first
   length plus two, a second `strcat` stores at the end of the first).  GCC does at -O1, -O2
   and -O3, clang at every level; GCC at -Os calls `strcat`.  `lit.S` is GCC's code of -O2,
   `lits.S` its code of -Os.
   SRC selects sources the code of `lit.S` is not the code of. */
typedef unsigned int size_t;
typedef unsigned int uint32_t;
size_t strlen(const char *);
char *strcpy(char *, const char *);
char *strcat(char *, const char *);
void *memcpy(void *, const void *, size_t);
void use(char *);
extern char g[32];

#ifndef SRC
#define SRC 0
#endif

/* One character and the terminator. */
void t_one(char *d) { strcat(d, "x"); }

void t_two(char *d) {
#if SRC == 1
  strcat(d, "xyz");
#else
  strcat(d, "xy");
#endif
}

/* The result is the destination. */
char *t_ret(char *d) { return strcat(d, "xy"); }

/* A long literal: copied to the end by a call of `memcpy`. */
void t_long(char *d) { strcat(d, "a string literal of some length, more than the compiler stores inline"); }

/* The length taken afterwards: the one the append found, and the literal's. */
size_t t_len(char *p) {
  strcat(p, "xy");
#if SRC == 2
  return strlen(p) + 1;
#else
  return strlen(p);
#endif
}

/* Twice: the second literal goes to the end of the first. */
void t_twice(char *d) {
  strcat(d, "x");
#if SRC == 3
  strcat(d, "z");
#else
  strcat(d, "y");
#endif
}

/* The length taken before: `strcat` appends at it. */
size_t t_after(char *d) {
  size_t n = strlen(d);
  strcat(d, "xy");
  return n;
}

/* Before and afterwards. */
size_t t_both(char *d) {
  size_t n = strlen(d);
  strcat(d, "xy");
  return n + strlen(d);
}

/* To a string in a local array that a call filled. */
void t_local(const char *s) {
  char b[32];
  strcpy(b, s);
  strcat(b, "xy");
  use(b);
}

/* And its length. */
size_t t_loclen(const char *s) {
  char b[32];
  strcpy(b, s);
  strcat(b, "xy");
  return strlen(b);
}

/* To a string the function stored, with a character that is not a constant. */
void t_digit(char *p, uint32_t v) {
  p[0] = (char)('0' + v % 10);
  p[1] = 0;
  strcat(p, "xy");
}

/* A store through another pointer first: the length is that of the string after it. */
void t_store(char *d, char *q) {
  *q = 0;
  strcat(d, "xy");
}

/* A call first. */
void t_call(char *d) {
  use(d);
  strcat(d, "xy");
}

void t_glob(void) { strcat(g, "xy"); }

/* Either of two literals. */
void t_cond(char *d, int c) {
  if (c)
    strcat(d, "x");
  else
    strcat(d, "yz");
}

/* A constant array for a literal. */
static const char suffix[] = "xy";
void t_arr(char *d) { strcat(d, suffix); }

/* The length of another string afterwards. */
size_t t_other(char *d, const char *q) {
  strcat(d, "xy");
  return strlen(q);
}

/* The string ended after its first character afterwards: the length is taken again (it
   is 1, the first character being one of the string's or the literal's). */
size_t t_cut(const char *s) {
  char b[32];
  strcpy(b, s);
  strcat(b, "xy");
  b[1] = 0;
  return strlen(b);
}

/* The same of a string that is not the function's. */
size_t t_cuts(char *d) {
  strcat(d, "xy");
  d[1] = 0;
  return strlen(d);
}

/* An empty literal: nothing is appended, and the compiler makes no call. */
void t_empty(char *d) { strcat(d, ""); }

/* A string that is no literal: the call stays. */
void t_var(char *d, const char *s) { strcat(d, s); }
