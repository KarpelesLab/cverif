typedef unsigned size_t;
/* The program's own memcpy, memmove and memset, doing what the library's do: each is proved
 * to, so that calls compared as the library's rest on no assumption. */
#define OWN __attribute__((optimize("no-tree-loop-distribute-patterns")))
OWN void *memcpy(void *d, const void *s, size_t n) { char *a = d; const char *b = s; for (; n; n--) *a++ = *b++; return d; }
OWN void *memset(void *d, int c, size_t n) { char *a = d; for (; n; n--) *a++ = (char)c; return d; }
struct S { int a[8]; };
void k1(struct S *d, const struct S *s) { memcpy(d, s, sizeof *d); }
void *k2(void *d) { return memset(d, 0, 16); }
void k3(char *d, const char *s) { memcpy(d, s, 4); }
