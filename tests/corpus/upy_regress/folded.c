/* A message chosen by comparing constant strings in an always-inline helper (a table of
   compressed texts looked up by the text itself): the compiler folds every comparison,
   so the binary never calls the program's own strcmp, which the source calls. */
#include <stddef.h>

int strcmp(const char *a, const char *b) {
    while (*a && *a == *b) {
        a++;
        b++;
    }
    return (unsigned char)*a - (unsigned char)*b;
}

typedef struct { int code; const char *text; } err_t;

static inline __attribute__((always_inline)) const char *packed(const char *msg) {
    if (strcmp(msg, "value too large") == 0) {
        return "\x01" "large";
    } else if (strcmp(msg, "no entry") == 0) {
#ifdef MUTANT_TEXT
        return "\x02" "entrz";
#else
        return "\x02" "entry";
#endif
    } else if (strcmp(msg, "bad length") == 0) {
        return "\x03" "length";
    }
    return msg;
}

void fail(err_t *e, int code, const char *text);
void note(int v);

/* A loop on the input, then an error on paths the loop decides. */
int sum_checked(err_t *e, const unsigned char *p, size_t n, int limit) {
    int sum = 0;
    for (size_t i = 0; i < n; i++) {
        sum += p[i];
        if (p[i] == 0xff) {
            note((int)i);
        }
    }
#ifdef MUTANT
    if (sum >= limit) {
#else
    if (sum > limit) {
#endif
        fail(e, 1, packed("value too large"));
        return -1;
    }
    if (n == 0) {
        fail(e, 2, packed("no entry"));
        return -2;
    }
    return sum;
}

__attribute__((noinline)) int strncmp(const char *a, const char *b, size_t n) {
    while (n != 0 && *a && *b) {
        unsigned char x = *a++;
        unsigned char y = *b++;
        --n;
        if (x != y) {
            return x < y ? -1 : 1;
        }
    }
    if (n == 0) {
        return 0;
    }
    return (unsigned char)*a - (unsigned char)*b;
}

unsigned report_match(size_t n);

unsigned match_prefix(const char *a, const char *b, size_t n) {
    if (n == 0 && *b == '_') {
        return 0;
    }
    if (strncmp(a, b, n) == 0) {
        return report_match(n);
    }
    return 0;
}
