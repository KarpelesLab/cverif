/* Callers of the program's memory routines and of the image's strlen, which callers compile
 * for the library's meaning of the names. */
typedef unsigned int size_t;
void *memcpy(void *, const void *, size_t);
void *memmove(void *, const void *, size_t);
void *memset(void *, int, size_t);
size_t strlen(const char *);

struct rec { int a, b, c; char tag[9]; };

void copy_rec(struct rec *d, const struct rec *s) { memcpy(d, s, sizeof *d); }
void copy_n(char *d, const char *s, size_t n) { memcpy(d, s, n); }
void move_n(char *d, const char *s, size_t n) { memmove(d, s, n); }
void clear_rec(struct rec *r) { memset(r, 0, sizeof *r); }
void fill_n(char *d, int c, size_t n) { memset(d, c, n); }
size_t len_plus(const char *s) { return strlen(s) + 1; }
int len_twice(const char *s) { return strlen(s) == strlen(s); }
