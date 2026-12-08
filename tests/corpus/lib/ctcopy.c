/* A constant-time function that gives memcpy secret bytes: its claim rests on the image's
   memcpy taking a time that does not depend on them. */
#include "cverif.h"
typedef unsigned int size_t;
void *memcpy(void *restrict, const void *restrict, size_t);
CT void ct_copy(unsigned char *SECRET d, const unsigned char *SECRET s, size_t n) { memcpy(d, s, n & 15); }
void _start(void) { for (;;) {} }
