/* Fortified library calls, written the way <string.h> and <stdio.h> expand under
 * _FORTIFY_SOURCE: the size of the destination object is whatever the compiler knows. */
typedef unsigned int size_t;
void *memcpy(void *, const void *, size_t);
void *memset(void *, int, size_t);
int snprintf(char *, size_t, const char *, ...);
unsigned put(const char *, unsigned);

#define bos0(p) __builtin_object_size(p, 0)

void copy_out(char *dst, const char *src, size_t n) {
    __builtin___memcpy_chk(dst, src, n, bos0(dst));
}

struct rec {
    int id;
    char name[12];
};

void rec_clear(struct rec *r) {
    __builtin___memset_chk(r->name, 0, sizeof r->name, bos0(r->name));
    r->id = 0;
}

int object_size_unknown(const char *p) {
    return __builtin_object_size(p, 0) == (size_t)-1 && __builtin_object_size(p, 2) == 0;
}

/* The compiler knows that this format produces at least three characters and drops the
 * test of the result; so must the comparison. */
void cursor_back(unsigned pos) {
    char cmd[8];
    int n = __builtin___snprintf_chk(cmd, sizeof cmd, 1, bos0(cmd), "\x1b[%u", pos);
    if (n > 0) {
        cmd[n] = 'D';
        put(cmd, n + 1);
    }
}
