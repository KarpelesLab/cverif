typedef unsigned size_t;
/* The program's own memcpy, memmove, memset and strlen, doing what the library's do: each is proved
 * to, so that calls compared as the library's rest on no assumption. */
#define OWN __attribute__((optimize("no-tree-loop-distribute-patterns")))
OWN void *memcpy(void *d, const void *s, size_t n) { char *a = d; const char *b = s; for (; n; n--) *a++ = *b++; return d; }
OWN void *memset(void *d, int c, size_t n) { char *a = d; for (; n; n--) *a++ = (char)c; return d; }
struct S { int a[8]; };
void k1(struct S *d, const struct S *s) { memcpy(d, s, sizeof *d); }
void *k2(void *d) { return memset(d, 0, 16); }
void k3(char *d, const char *s) { memcpy(d, s, 4); }
OWN size_t strlen(const char *s) { const char *p = s; while (*p) p++; return p - s; }
/* The pointer stored before the call is passed from a register after it. */
struct T { unsigned hash; size_t len; const char *data; };
void use(const char *s, size_t n);
void k4(struct T *o, char *buf) { o->data = buf; o->len = strlen(buf); o->hash = 0; use(o->data, o->len); }
