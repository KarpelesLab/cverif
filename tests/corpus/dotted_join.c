/* The dotted name of an import put together in an `alloca` block, modelled on MicroPython's
   `do_import_name`.  Each MUTANT changes the binary. */
#include <stddef.h>
void copy_bytes(void *dest, const void *src, size_t n);

size_t name_len(unsigned id);
const unsigned char *name_data(unsigned id, size_t *len);
unsigned name_from(const char *s, size_t len);

/* gcc -Os stores the '.' of the second loop at the end of each iteration but the last, before
   the jump back to its head: the source's block after the store goes with that head. */
unsigned dotted_join(const unsigned *ids, size_t n) {
    if (n == 0) {
        __builtin_unreachable();
    }
    size_t len = n - 1;
    for (size_t i = 0; i < n; i++) {
        len += name_len(ids[i]);
    }
    char *buf = __builtin_alloca(len);
    char *dest = buf;
    for (size_t i = 0; i < n; i++) {
        if (i > 0) {
#if MUTANT == 1
            *dest++ = ',';
#else
            *dest++ = '.';
#endif
        }
        size_t src_len;
        const unsigned char *src = name_data(ids[i], &src_len);
#if MUTANT == 2
        copy_bytes(dest, src, src_len - 1);
#else
        copy_bytes(dest, src, src_len);
#endif
        dest += src_len;
    }
#if MUTANT == 3
    return name_from(buf, len - 1);
#else
    return name_from(buf, len);
#endif
}
