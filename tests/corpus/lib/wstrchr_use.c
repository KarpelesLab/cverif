/* A caller of the image's strchr, which the caller compiles for the C library's meaning. */
char *strchr(const char *, int);

char *find(const char *s, int c) { return strchr(s, c); }
void _start(void) { for (;;); }
