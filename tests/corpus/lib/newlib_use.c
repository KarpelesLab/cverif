/* Callers of the C library's memory and string routines, linked with newlib (-lc): the
 * routines are the library's code for the core, proved against their contracts. */
typedef unsigned int size_t;
void *memcpy(void *, const void *, size_t);
void *memmove(void *, const void *, size_t);
void *memset(void *, int, size_t);
size_t strlen(const char *);
char *strchr(const char *, int);
void *memchr(const void *, int, size_t);
char *strrchr(const char *, int);

void *copy(void *d, const void *s, size_t n) { return memcpy(d, s, n); }
void *move(void *d, const void *s, size_t n) { return memmove(d, s, n); }
void *fill(void *d, int c, size_t n) { return memset(d, c, n); }
size_t len(const char *s) { return strlen(s); }
char *chr(const char *s, int c) { return strchr(s, c); }
void *mchr(const void *s, int c, size_t n) { return memchr(s, c, n); }
char *rchr(const char *s, int c) { return strrchr(s, c); }
void _start(void) { for (;;); }
