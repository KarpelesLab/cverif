/* Callers of the strncpy of strncpy.S (#135). */
typedef unsigned int size_t;
char *strncpy(char *restrict d, const char *restrict s, size_t n);

char name[16];
void set_name(const char *s) { strncpy(name, s, sizeof name - 1); }
char *copy_n(char *restrict d, const char *restrict s, size_t n) { return strncpy(d, s, n); }

void _start(void) { for (;;); }
