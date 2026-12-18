/* Callers of library routines whose time depends on the data they are given (follow-up to
 * #180): the length of a string (wstrlen.c), a bounded string copy (strncpy.S) and a
 * 64-bit division (libgcc's).  Each takes a value `k` that never reaches the routine.
 * The marks are given by the test: `k` secret, or what the routine reads. */
typedef unsigned int size_t;
size_t strlen(const char *);
char *strncpy(char *restrict, const char *restrict, size_t);

char name[16];
unsigned len_of(const char *s, unsigned k) { return strlen(s) ^ k; }
unsigned set_name(const char *s, unsigned k) {
    strncpy(name, s, sizeof name - 1);
    return k + 1;
}
unsigned long long quotient(unsigned long long a, unsigned long long b, unsigned k) { return a / b + k; }

void _start(void) { for (;;); }
