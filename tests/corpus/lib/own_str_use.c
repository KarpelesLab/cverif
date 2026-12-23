/* Callers of the compiler's built-in comparison, string copy and search, in a program that
 * defines functions of those names (own_str_lib.c): where the compiler leaves the work to
 * the symbol, the code there is the program's, and what the callers are compiled for is the
 * C library's function. */
typedef unsigned int size_t;
int memcmp(const void *, const void *, size_t);
int strcmp(const char *, const char *);
char *strcpy(char *, const char *);
char *strchr(const char *, int);

int same_bytes(const void *a, const void *b, size_t n) { return __builtin_memcmp(a, b, n) == 0; }
int sorts_before(const char *a, const char *b) { return __builtin_strcmp(a, b) < 0; }
char *copy_name(char *d, const char *s) { return __builtin_strcpy(d, s); }
int has_char(const char *s, int c) { return __builtin_strchr(s, c) != 0; }
void _start(void) { for (;;); }
