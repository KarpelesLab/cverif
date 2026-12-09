/* Callers of the memset and memcmp of rust_thunks.S (#135): weak wrappers tail-jumping to
 * compiler_builtins' routines. */
typedef unsigned int size_t;
void *memset(void *d, int c, size_t n);
int memcmp(const void *a, const void *b, size_t n);

void fill(char *p, int c, size_t n) { memset(p, c, n); }
int same(const char *p, const char *q, size_t n) { return memcmp(p, q, n) == 0; }
int order(const char *p, const char *q, size_t n) { return memcmp(p, q, n) < 0; }

void _start(void) { for (;;); }
