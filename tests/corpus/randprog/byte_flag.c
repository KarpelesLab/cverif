/* Reduced from a random program (seed 3049): one-byte statics that only ever hold their initial
 * value or one other constant are kept by clang as a flag of the same size.  The flag starts
 * clear whatever the initial value, and holds 1 for the other constant: cverif reported a data
 * difference and mismatches.  Such objects are now not bound, and what depends on them is
 * unsupported. */
#include <stdint.h>

static uint8_t state = 0;
static uint8_t mode = 0xf6;

void set_state(void) { state = 5; }
int get_state(void) { return state + 1; }

void clear_mode(void) { mode = 0; }
int get_mode(void) { return mode; }
