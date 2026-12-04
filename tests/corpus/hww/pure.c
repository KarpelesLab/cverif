/* Calls of the C library's pure functions that the compiler makes once where the source
   makes them twice (Trezor One's recovery_scrambledword: strlen(word) twice on an
   unchanged string).  Built with -DMUTANT=n, the binary of function n reuses a value it
   may not reuse, or misses a call; the source stays as below. */
typedef unsigned int size_t;
size_t strlen(const char *);
int strcmp(const char *, const char *);
char *strchr(const char *, int);
int memcmp(const void *, const void *, size_t);
void *memcpy(void *, const void *, size_t);
int find_word(const char *w);
void wipe(void *p, size_t n);
void fail(void);
void touch(void);
int found;

void scrambled(const char *word) {
  int index = -1;
  char buffer[9] = {0};
  int word_len = strlen(word);
  if (word_len <= 8) {
    memcpy(buffer, word, strlen(word));
    index = find_word(buffer);
    wipe(buffer, sizeof(buffer));
  }
  if (index < 0) {
    fail();
    return;
  }
  found = index;
}

int twice_cmp(const char *a, const char *b) {
  if (strcmp(a, b) == 0) return 1;
  return strcmp(a, b) > 0 ? 2 : 3;
}

int chr(const char *s, int c) {
  const char *p = strchr(s, c);
  if (!p) return -1;
  return strchr(s, c) - s;
}

int mc(const void *a, const void *b, size_t n) {
  if (memcmp(a, b, n)) return memcmp(a, b, n) < 0;
  return 7;
}

/* 1: the string changes between the calls; the binary reuses the first length. */
int stale(char *s) {
#if MUTANT == 1
  int n = strlen(s);
  int m = strlen(s);
  s[0] = 'x';
#else
  int n = strlen(s);
  s[0] = 'x';
  int m = strlen(s);
#endif
  return n + m;
}

/* 2: other arguments; the binary reuses strcmp(a, b) for strcmp(b, a). */
int swapped(const char *a, const char *b) {
#if MUTANT == 2
  int x = strcmp(a, b);
  int y = strcmp(a, b);
#else
  int x = strcmp(a, b);
  int y = strcmp(b, a);
#endif
  return x * 3 + y;
}

/* 3: a call in between (which may change the string); the binary reuses the length. */
int across(const char *s) {
#if MUTANT == 3
  int n = strlen(s);
  touch();
  return n + n;
#else
  int n = strlen(s);
  touch();
  return n + strlen(s);
#endif
}

/* 4: the binary calls again after a store the source makes after both calls. */
int late(char *s) {
#if MUTANT == 4
  int n = strlen(s);
  s[1] = 0;
  int m = strlen(s);
#else
  int n = strlen(s);
  int m = strlen(s);
  s[1] = 0;
#endif
  return n * 2 + m;
}

/* 5: the local the string is in changes between the calls. */
int local_buf(const char *w) {
  char b[8];
  memcpy(b, w, 7);
  b[7] = 0;
#if MUTANT == 5
  int n = strlen(b);
  b[2] = 0;
  return n + n;
#else
  int n = strlen(b);
  b[2] = 0;
  return n + strlen(b);
#endif
}

/* 6: the order of two different pure calls is kept; the binary passes them crossed. */
int order(const char *a, const char *b) {
#if MUTANT == 6
  int x = strlen(b);
  int y = strlen(a);
#else
  int x = strlen(a);
  int y = strlen(b);
#endif
  return x - y + strlen(a);
}

/* memcpy writes its destination only: a length loaded before it is still good after it. */
int keep(const size_t *lenp, const char *s) {
  char buf[16];
  size_t l = *lenp & 15;
  memcpy(buf, s, l);
  buf[l] = 0;
  int r = (int)*lenp;
  return find_word(buf) + r;
}

/* 7: the destination may be where the value is: the binary keeps it across the copy. */
int clobbered(int *p, char *d, const char *s, size_t n) {
  int a = *p;
  memcpy(d, s, n);
#if MUTANT == 7
  return a + a;
#else
  return a + *p;
#endif
}
