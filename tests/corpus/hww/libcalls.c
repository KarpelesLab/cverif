/* Calls of the C library the compiler knows (GitHub issues #17, #35, #37): folded into the
   bytes they read (strcmp(s, "") as s[0], strlen(s) == 0 as s[0] == 0, memcmp of four bytes
   as a word), bounded (strlen of an array, strnlen), rewritten (strncmp as strcmp), writing
   their destination only (strncpy, memcpy into part of a local), a copy of length 0 still
   called, and a pure call made again by a loop the compiler made of a recursion.  Built with
   -DMUTANT=n, the binary of the function named at n does something else; the source stays as
   below. */
typedef unsigned int size_t;
typedef unsigned char uint8_t;
size_t strlen(const char *);
size_t strnlen(const char *, size_t);
int strcmp(const char *, const char *);
int strncmp(const char *, const char *, size_t);
int memcmp(const void *, const void *, size_t);
char *strncpy(char *, const char *, size_t);
void *memcpy(void *, const void *, size_t);
void use(const void *);
void sent(int);

/* 1: the binary compares another byte with the empty string. */
int cmp_empty(const char *s) {
#if MUTANT == 1
  return strcmp(s + 1, "");
#else
  return strcmp(s, "");
#endif
}

int cmp_empty_first(const char *s) { return strcmp("", s) < 0; }

/* 2: the binary tests another byte; 3: it takes a non-empty string for a longer one. */
int len_zero(const char *s) {
#if MUTANT == 2
  if (strlen(s + 1) == 0) return 1;
#else
  if (strlen(s) == 0) return 1;
#endif
  return 2;
}

int len_more(const char *s) {
#if MUTANT == 3
  return s[0] != 0;
#else
  return strlen(s) > 1;
#endif
}

/* strncmp with a bound beyond the literal's terminator is strcmp; 4: a bound within it is
   not. */
int ncmp_lit(const char *s) { return strncmp(s, "name", sizeof "name") == 0; }

int ncmp_short(const char *s) {
#if MUTANT == 4
  return strcmp(s, "abc") == 0;
#else
  return strncmp(s, "abc", 3) == 0;
#endif
}

/* The length of a string in an array is less than its size; 5: not of a trailing member,
   which may be used as a flexible one. */
struct coin {
  char name[8];
  int decimals;
};
struct tail {
  int kind;
  char name[8];
};

int len_member(const struct coin *c) {
  size_t n = strlen(c->name);
  if (n > 7) return -1;
  return n;
}

int len_local(void) {
  char b[16];
  use(b);
  size_t n = strlen(b);
  if (n >= 16) return -1;
  return n;
}

int len_trailing(const struct tail *t) {
#if MUTANT == 5
  return strlen(t->name);
#else
  size_t n = strlen(t->name);
  if (n > 7) return -1;
  return n;
#endif
}

/* strnlen(s, n) is at most n (OneKey's se_get_string_length); 6: not less. */
int nlen(const char *s) {
  size_t n = strnlen(s, 51);
  if (n > 50) return -1;
  return n;
}

int nlen_less(const char *s) {
#if MUTANT == 6
  return strnlen(s, 10);
#else
  size_t n = strnlen(s, 10);
  if (n > 9) return -1;
  return n;
#endif
}

/* memcmp of a few bytes equal to zero exactly when the bytes are (KeepKey's
   zx_isZxApproveLiquid); 7: the binary compares fewer. */
int selector(const uint8_t *d) {
#if MUTANT == 7
  if (memcmp(d, "\x09\x5e\xa7\xb3", 3) == 0) return 1;
#else
  if (memcmp(d, "\x09\x5e\xa7\xb3", 4) == 0) return 1;
#endif
  return 0;
}

/* strncpy into a local writes the n bytes of its destination only (OneKey's is_sorted);
   8: the binary keeps a byte the copy may write. */
typedef struct {
  const char *buffer;
  int n;
} Json;

int is_sorted(const Json *json, int a, int b) {
  char ka[16], kb[16];
  strncpy(ka, json->buffer + a, 15);
  ka[15] = 0;
  strncpy(kb, json->buffer + b, 15);
  kb[15] = 0;
  return strcmp(ka, kb) <= 0;
}

int ncpy_into(const char *s, char x, size_t n) {
  char b[8];
  b[3] = x;
  strncpy(b, s, n % 7 + 1);
#if MUTANT == 8
  return b[0] + x;
#else
  return b[0] + b[3];
#endif
}

/* memchr writes no memory: a length kept in a register across it (OneKey's se_get_sn). */
void *memchr(const void *, int, size_t);
void memzero(void *, size_t);
int transmit(uint8_t *cmd, size_t n, uint8_t *resp, unsigned short *resp_len);

char *get_sn(void) {
  uint8_t get[5] = {0x00, 0xf5, 0x00, 0x00, 0x00};
  static char sn[33] = {0};
  unsigned short sn_len = sizeof(sn) - 1;
  memzero(sn, sizeof(sn));
  if (!transmit(get, sizeof(get), (uint8_t *)sn, &sn_len) || sn_len == 0 || sn_len >= sizeof(sn) ||
      memchr(sn, '\0', sn_len) != 0) {
    memzero(sn, sizeof(sn));
    return 0;
  }
  sn[sn_len] = '\0';
  return sn;
}

/* A copy into part of a local leaves the bytes outside it as they were (OneKey's
   se_verifyPin: pin_buf[0], below the copy); 9: not those inside it. */
int verify_pin(const char *pin, int type) {
  uint8_t pin_buf[52] = {0};
  size_t pin_len = strnlen(pin, 51);
  if (pin_len > 50) return 0;
  if (type >= 2) return 0;
  pin_buf[0] = (uint8_t)pin_len;
  pin_buf[1] = 0x5a;
  memcpy(pin_buf + 1, pin, pin_len);
  uint8_t data_len = pin_buf[0] + 2;
  pin_buf[pin_buf[0] + 1] = type;
#if MUTANT == 9
  use(pin_buf);
  return data_len + 0x5a;
#else
  use(pin_buf);
  return data_len + pin_buf[1];
#endif
}

/* A copy whose length is 0 on the path is still the call the binary makes (OneKey's
   ecdsa_sig_from_der, a DER integer of length 0); 10: the binary copies to another place. */
int two_copies(uint8_t *sig, const uint8_t *r, size_t r_len, const uint8_t *s, size_t s_len) {
  if (r_len > 32 || s_len > 32) return 1;
  while (r_len > 0 && *r == 0) {
    --r_len;
    ++r;
  }
#if MUTANT == 10
  memcpy(sig + 33 - r_len, r, r_len);
#else
  memcpy(sig + 32 - r_len, r, r_len);
#endif
  memcpy(sig + 64 - s_len, s, s_len);
  sent(r_len);
  return 0;
}

/* A recursion on swapped arguments that GCC makes a loop, calling strlen again on both
   (Trezor One's and OneKey's nem_mosaicCompare); 11: the binary recurs on other arguments. */
typedef struct {
  const char *namespace;
  const char *mosaic;
} NEMMosaic;

int nem_mosaicCompare(const NEMMosaic *a, const NEMMosaic *b) {
  size_t namespace_length = strlen(a->namespace);
  if (namespace_length > strlen(b->namespace)) {
#if MUTANT == 11
    return -nem_mosaicCompare(b, b);
#else
    return -nem_mosaicCompare(b, a);
#endif
  }
  int r = strncmp(a->namespace, b->namespace, namespace_length);
  if (r == 0 && b->namespace[namespace_length] != '\0') {
    r = (':' - b->namespace[namespace_length]);
  }
  if (r == 0) {
    r = strcmp(a->mosaic, b->mosaic);
  }
  return r;
}

/* Pure calls the binary makes in the other order, over memory nothing changed in between
   (#39, as GCC at -O2 in nem_mosaicCompare); 12: the binary makes them so, which is the same
   (proved); 13: it takes one result for the other; 14: it makes the second before a store
   the source makes between them. */
int lens(const char *a, const char *b) {
#if MUTANT == 12 || MUTANT == 13
  size_t lb = strlen(b);
  size_t la = strlen(a);
#else
  size_t la = strlen(a);
  size_t lb = strlen(b);
#endif
#if MUTANT == 13
  return lb * 3 + la;
#else
  return la * 3 + lb;
#endif
}

int lens_store(const char *a, const char *b, char *p) {
#if MUTANT == 14
  size_t lb = strlen(b);
  size_t la = strlen(a);
  *p = 0;
#else
  size_t la = strlen(a);
  *p = 0;
  size_t lb = strlen(b);
#endif
  return la * 3 + lb;
}

/* sprintf and snprintf that GCC folds to strcpy (#39: OneKey's
   snprintf(dot_start + 6, 5, "%s", " CFX")); 15: the binary copies another string; 16: it
   copies where the source's string does not fit; 17: where the format is not "%s" alone;
   18: memcpy of the literal without its terminator. */
int sprintf(char *, const char *, ...);
int snprintf(char *, size_t, const char *, ...);
char *strcpy(char *, const char *);

void put_str(char *d, const char *s) {
#if MUTANT == 15
  strcpy(d, s + 1);
#else
  sprintf(d, "%s", s);
#endif
}

void put_used(char *d, const char *s) {
  sprintf(d, "%s", s);
  use(d);
}

/* 21 (built with -fno-builtin): the binary's bound cuts the string. */
void put_lit(char *dot_start) {
#if MUTANT == 21
  snprintf(dot_start + 6, 4, "%s", " CFX");
#else
  snprintf(dot_start + 6, 5, "%s", " CFX");
#endif
}

void put_plain(char *d) { snprintf(d, 6, "hello"); }

void put_cut(char *d) {
#if MUTANT == 16
  strcpy(d, " CFX");
#else
  snprintf(d, 4, "%s", " CFX");
#endif
}

void put_fmt(char *d, const char *s) {
#if MUTANT == 17
  strcpy(d, s);
#else
  sprintf(d, "%s!", s);
#endif
}

#define LONG "0123456789abcdefghijklmnopqrstuvwxyz0123456789"
void put_long(char *d) {
#if MUTANT == 18
  memcpy(d, LONG, sizeof LONG - 1);
#else
  snprintf(d, 64, "%s", LONG);
#endif
}

/* Stores to bytes a following copy overwrites, which GCC drops (#39: b[4], b[11]); 19: the
   binary drops the store to the byte below the copy; 20: to the byte above it. */
void ncpy_over(const char *s) {
  char b[16];
  b[0] = 'a';
  b[1] = 'b';
  b[2] = 'c';
#if MUTANT != 19
  b[3] = ':';
#endif
  b[4] = 0;
  b[11] = 1;
#if MUTANT != 20
  b[12] = 2;
#endif
  strncpy(b + 4, s, 8);
  use(b);
}
