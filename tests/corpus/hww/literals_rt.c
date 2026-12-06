/* The library of the literals_*.c program (not given as source). */
typedef unsigned int size_t;
int memcmp(const void *a, const void *b, size_t n) {
  const unsigned char *p = a, *q = b;
  for (; n; n--, p++, q++)
    if (*p != *q) return *p - *q;
  return 0;
}
void take(const char *p) { (void)p; }
