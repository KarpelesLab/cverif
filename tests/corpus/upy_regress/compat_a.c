#include "compat.h"

/* The pointer may be `run_double`, which the other unit defines with its own `struct job`:
 * the same type, so the call is defined and must be compared on that path too. */
int dispatch(struct job *j) {
#ifdef MUTANT
    if (j->run == run_double) {
        return 0;
    }
#endif
    return j->run(j);
}
