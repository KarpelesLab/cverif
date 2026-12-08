/* `dotted_join.c` with the C library's `memcpy` for the copies, as MicroPython's
   `do_import_name` has: the length `name_data` stores in a local is the copy's length and,
   after the copy, how far `dest` moves.  The compilers keep the length they loaded before the
   call, which is right because `memcpy` writes only into the `alloca` block.  Each MUTANT
   changes the binary.  OPAQUE_COPY makes the copies calls of a function declared without
   `restrict`, of which the compiler knows nothing (`tests/loops5.rs` compares the code). */
#include <stddef.h>
#ifdef OPAQUE_COPY
void *opaque_copy(void *, const void *, size_t);
#define memcpy opaque_copy
#else
#include <string.h>
#endif

size_t name_len(unsigned id);
const unsigned char *name_data(unsigned id, size_t *len);
unsigned name_from(const char *s, size_t len);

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
            *dest++ = '/';
#else
            *dest++ = '.';
#endif
        }
        size_t src_len;
        const unsigned char *src = name_data(ids[i], &src_len);
#if MUTANT == 2
        memcpy(dest, src, src_len - 1);
#else
        memcpy(dest, src, src_len);
#endif
#if MUTANT == 3
        dest += src_len - 1;
#else
        dest += src_len;
#endif
    }
    return name_from(buf, len);
}
