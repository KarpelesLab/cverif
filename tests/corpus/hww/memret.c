/* What memcpy, memmove and memset return is their destination (C11 7.24.2.1, 7.24.2.2,
   7.24.6.1; GitHub issue #42): GCC at -Os reads through the value the call returned where the
   source reads its destination, also in a freestanding program and in a function checked for
   constant time.  Built with -DMUTANT=n, the binary of the function named at n does something
   else; the source stays as below. */
#include "../../../include/cverif.h"
typedef unsigned int size_t;
typedef unsigned char uint8_t;
typedef unsigned int uintptr_t;
void *memcpy(void *, const void *, size_t);
void *memmove(void *, const void *, size_t);
void *memset(void *, int, size_t);

uint8_t g_buf[16];
static const uint8_t tbl[16] = {7, 3, 9, 12, 0, 5, 14, 1, 8, 2, 15, 6, 11, 4, 10, 13};

/* 1: the binary reads the next byte. */
int copy_then_read(const uint8_t *src, unsigned n) {
  memcpy(g_buf, src, n & 15);
#if MUTANT == 1
  return g_buf[1];
#else
  return g_buf[0];
#endif
}

/* 2: the binary reads the source's first byte, as if memcpy returned its source. */
int copy_then_read_src(const uint8_t *src, unsigned n) {
  memcpy(g_buf, src, n & 15);
#if MUTANT == 2
  return src[0];
#else
  return g_buf[0];
#endif
}

/* 3: the binary reads another byte. */
int set_then_read(uint8_t v, unsigned n) {
  memset(g_buf, v, n & 15);
#if MUTANT == 3
  return g_buf[0];
#else
  return g_buf[1];
#endif
}

int move_then_read(const uint8_t *src, unsigned n) {
  memmove(g_buf, src, n & 15);
  return g_buf[2];
}

/* 4: the binary adds another byte. */
int copy_to(uint8_t *out, const uint8_t *s, unsigned n) {
  memcpy(out, s, n);
#if MUTANT == 4
  return out[0] + out[2];
#else
  return out[0] + out[1];
#endif
}

/* 5: the binary returns the byte after the destination. */
uint8_t *ret_copy(uint8_t *d, const uint8_t *s, size_t n) {
#if MUTANT == 5
  return (uint8_t *)memcpy(d, s, n) + 1;
#else
  return memcpy(d, s, n);
#endif
}

/* Constant time: the destination is a public address, the bytes copied stay secret. */
CT int ct_copy_read(const uint8_t *SECRET k, unsigned n) {
  memcpy(g_buf, k, n & 15);
  return g_buf[0];
}

/* 6: the binary indexes the table with the next address. */
CT int ct_index(uint8_t *d, const uint8_t *SECRET k, unsigned n) {
  uint8_t *p = memcpy(d, k, n);
#if MUTANT == 6
  return tbl[((uintptr_t)p + 1) & 15];
#else
  return tbl[(uintptr_t)p & 15];
#endif
}
