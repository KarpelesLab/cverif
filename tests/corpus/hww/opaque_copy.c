/* Issue #123: a fixed-size memcpy that GCC (-mno-unaligned-access) makes a call of the
   library's memcpy, whose source pointer a callee cverif does not follow wrote into a local
   it was given: through a pointer (MicroPython's mp_to_ptr, after the type's get_buffer
   slot), or an external function whose source is not given. */
#include <string.h>
#include <stddef.h>

typedef struct {
    void *buf;
    size_t len;
} bi_t;

int get(void *, bi_t *);
void f(void *);

void *call_cb(void *o, int (*get_cb)(void *, bi_t *), void (*f_cb)(void *)) {
    bi_t b;
    void *r = NULL;
    if (get_cb(o, &b) == 4 && b.buf != NULL)
        memcpy(&r, b.buf, sizeof(r));
    f_cb(r);
    return o;
}

void *call_ext(void *o) {
    bi_t b;
    void *r = NULL;
    if (get(o, &b) == 4 && b.buf != NULL)
        memcpy(&r, b.buf, sizeof(r));
    f(r);
    return o;
}
