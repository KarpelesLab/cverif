/* Reduced from a random program (seed 1002): no valid pointer can point into a static object
 * whose address the program never takes, so a character pointer received from the caller does
 * not alias it, and compilers keep values loaded through the pointer across stores to the
 * object.  cverif let the pointer land in the object and reported a mismatch. */
#include <stdint.h>

static uint16_t counter;
static uint8_t log_buf[8];

int reload(const char *p, uint16_t v) {
    char before = *p;
    counter = v;
    return before + *p;
}

int reload_elem(const unsigned char *p, unsigned i, uint8_t v) {
    unsigned char before = p[1];
    log_buf[i & 7] = v;
    return before - p[1];
}

uint16_t get_counter(void) { return counter + log_buf[3]; }
