/* Stores through the pointer a search of the C library returns.  The pointer lies in what
   was searched, which the compilers know: a value loaded from elsewhere before the store is
   still good after it, and the binary may keep it in a register. */
typedef unsigned int size_t;
char *strchr(const char *, int);
char *strrchr(const char *, int);
void *memchr(const void *, int, size_t);
void take(char *s, int before, int after);
void fill(char *);

extern char line[16];
extern int seen;

/* The byte of the parameter, loaded before the call, is not changed by the store. */
void cut_at_colon(const char *t) {
    char a[8];
    fill(a);
    char x = *t;
    char *p = strchr(a, ':');
    if (p)
        *p = 0;
    take(a, x, *t);
}

/* Nor is a global beside the one searched. */
void cut_line(void) {
    int before = seen;
    char *p = strchr(line, ',');
    if (p)
        *p = 0;
    take(line, before, seen);
}

/* The same for memchr and strrchr. */
void cut_block(const char *t) {
    char a[8];
    fill(a);
    char x = *t;
    char *p = memchr(a, ';', 8);
    if (p)
        *p = 0;
    take(a, x, *t);
}

void cut_last(const char *t) {
    char a[8];
    fill(a);
    char x = *t;
    char *p = strrchr(a, '/');
    if (p)
        *p = 0;
    take(a, x, *t);
}

/* A byte of what was searched may be the one stored to: read again after the store. */
void cut_first(void) {
    char a[8];
    fill(a);
    char x = a[0];
    char *p = strchr(a, '=');
    if (p)
        *p = 0;
    take(a, x, a[0]);
}

/* A search for the terminator is a pointer to it: s plus the string's length, which GCC and
   clang compute with strlen. */
char *end_of(char *s) {
    return strchr(s, 0);
}

char *last_end(char *s) {
    return strrchr(s, '\0');
}
