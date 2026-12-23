/* The function of issue #238: a letter, then a digit written by an inlined helper that stores
   the terminator after it, and the length of the result.  GCC at -O2 returns 2 without
   calling `strlen`.  (The helper of the issue returns a string literal on error; a constant
   array stands for it here, the literal's address being another matter.) */
typedef unsigned char uint8_t;
typedef unsigned short uint16_t;
typedef unsigned int uint32_t;
typedef unsigned int size_t;
void *memset(void *, int, size_t);
size_t strlen(const char *);

static const char small[] = "Buffer too small";

static inline const char *to_str(char *data, int dataLen, uint32_t v) {
  if (dataLen < 2) return small;
  data[0] = (char)('0' + v % 10);
  data[1] = 0;
  return 0;
}

uint16_t fmt(uint8_t *out, uint16_t size, uint32_t v) {
  if (out == 0 || size < 2u) return 0;
  memset(out, 0, size);
  out[0] = 'f';
  if (to_str((char *)out + 1, size - 2, v) != 0) return 0;
  return (uint16_t)strlen((const char *)out);
}
