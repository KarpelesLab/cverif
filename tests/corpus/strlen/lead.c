/* Issue #238: the length of a string whose first bytes the function stored itself.  GCC's
   strlen pass computes `strlen(p)` from the stores before the call: a constant where it
   knows bytes that are not null and the terminator after them, a lower bound where it
   knows only the bytes.  SRC selects sources the folded code is not the code of. */
typedef unsigned char uint8_t;
typedef unsigned short uint16_t;
typedef unsigned int uint32_t;
typedef unsigned int size_t;
void *memset(void *, int, size_t);
void *memcpy(void *, const void *, size_t);
size_t strlen(const char *);
char *strcpy(char *, const char *);

#ifndef SRC
#define SRC 0
#endif

/* The issue's function without its error path: a letter, a digit and the terminator. */
uint16_t tag(uint8_t *out, uint16_t size, uint32_t v) {
  if (out == 0 || size < 4u) return 0;
  memset(out, 0, size);
  out[0] = 'f';
  out[1] = (char)('0' + v % 10);
  out[2] = 0;
  return (uint16_t)strlen((const char *)out);
}

/* One byte that is not null and the terminator. */
size_t one(char *out, uint32_t v) {
  out[0] = (char)('0' + (v & 7));
  out[1] = 0;
  return strlen(out);
}

/* Three bytes known by their ranges only. */
size_t three(char *out, uint32_t v) {
  out[0] = (char)('a' + (v & 3));
  out[1] = (char)('0' + (v >> 29));
  out[2] = (char)('A' + ((v >> 8) & 15));
  out[3] = 0;
  return strlen(out);
}

/* The second byte may be null: the length is 1 or 2. */
size_t maybe(char *out, uint32_t v) {
  out[0] = 'f';
  out[1] = (char)v;
  out[2] = 0;
  return strlen(out);
}

/* The second byte is stored on one path only. */
size_t cond(char *out, int c) {
  out[0] = 'f';
  out[1] = 0;
  if (c) out[1] = 'g';
  out[2] = 0;
  return strlen(out);
}

/* No terminator stored: the length is 2 or more. */
size_t open(char *out, uint32_t v) {
  out[0] = 'f';
  out[1] = (char)('0' + (v & 7));
  return strlen(out);
}

/* A comparison with the bound the stores give. */
int below(char *out) {
  out[0] = 'f';
  out[1] = 'g';
#if SRC == 1
  return strlen(out) < 3;
#else
  return strlen(out) < 2;
#endif
}

/* The terminator moved back. */
size_t cut(char *out) {
  out[0] = 'a';
  out[1] = 'b';
  out[2] = 'c';
  out[3] = 0;
#if SRC == 2
  out[2] = 0;
#else
  out[1] = 0;
#endif
  return strlen(out);
}

/* A copied string constant, longer than the bytes compared for other functions. */
size_t copied(char *out) {
  strcpy(out, "0123456789012345678901234567890123456789");
  return strlen(out);
}

/* Copied bytes with their terminator. */
size_t bytes(char *out) {
  memcpy(out, "abc", 4);
  return strlen(out);
}

/* A constant array of the program. */
static const char name[] = "cverif";
size_t constant(void) { return strlen(name); }

/* One stored byte, the rest as it was (`lead.S` has code that takes the length after it). */
size_t off1(char *out) {
  out[0] = 'f';
  return strlen(out);
}

/* Two stored bytes, the rest as it was. */
size_t off2(char *out, uint32_t v) {
  out[0] = 'f';
  out[1] = (char)('0' + (v & 7));
  return strlen(out);
}

/* Two stored bytes of which the second may be null. */
size_t offm(char *out, uint32_t v) {
  out[0] = 'f';
  out[1] = (char)v;
  return strlen(out);
}

/* The length used with the bound the stores give: the test cannot fail, and GCC drops it
   and keeps the call. */
int bound(char *out, uint32_t v) {
  out[0] = 'f';
  out[1] = (char)('0' + (v & 7));
  size_t n = strlen(out);
#if SRC == 3
  if (n < 3) return -1;
#else
  if (n < 2) return -1;
#endif
  return (int)n;
}
