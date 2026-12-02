/* Reduced from a random program (seed 2011): a static that only ever holds its initial value
 * or one other constant is stored by clang as a one-byte flag (LLVM's global shrinking).  Its
 * bytes no longer mean what the source's do; cverif compared them and reported mismatches and
 * data differences.  Such an object is now not bound to its symbol: what depends on it is
 * unsupported, and nothing is claimed either way. */
#include <stdint.h>

static uint32_t mode = 0;

void set_mode(void) { mode = '~'; }

uint32_t get_mode(void) { return mode; }

uint32_t other(uint32_t x) { return x + 1u; }
