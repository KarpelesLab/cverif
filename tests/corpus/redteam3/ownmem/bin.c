typedef unsigned size_t;
int hits;
void *memcpy(void *d, const void *s, size_t n) { char *a = d; const char *b = s; hits++; while (n--) *a++ = *b++; return d; }
void *memset(void *d, int c, size_t n) { char *a = d; while (n--) *a++ = c; return (char *)d + 1; }
struct S { int a[8]; };
void m1(struct S *d, const struct S *s) { *d = *s; }
void *m2(void *d) { __builtin_memset(d, 0, 16); return d; }
int m3(char *d, const char *s) { __builtin_memcpy(d, s, 4); return hits; }
const char *m4(void) { return "abd"; }
int m5(void) { return "abcd"[3]; }
__attribute__((optimize("no-tree-loop-distribute-patterns"))) size_t strlen(const char *s) { size_t n = 0; while (s[n]) n++; return n + 1; }
int m6(const char *s) { return strlen(s) == 0; }
