/* A caller of memset, linked with a memset of its own (bad.S, BAD=24 and 25). */
typedef unsigned int size_t;
void *memset(void *, int, size_t);

void *fill(void *d, int c, size_t n) { return memset(d, c, n); }
void _start(void) { for (;;); }
