#include "compat.h"

#ifndef MUTANT
#define MUTANT 0
#endif

/* The pointer may be `run_double`, which the other unit defines with its own `struct job`:
 * the same type, so the call is defined and must be compared on that path too. */
int dispatch(struct job *j) {
#if MUTANT
    if (j->run == run_double) {
        return 0;
    }
#endif
    return j->run(j);
}

/* Reading a field through j must not rule out an object declared
 * with the same header in the other translation unit. */
int job_kind(const struct job *j, int fallback) {
    if (!j->id) {
        return 0;
    }
    if (j == &doubler) {
        return 10 + (MUTANT == 1);
    }
    if (j == &queue.waiting[1]) {
        return 20 + (MUTANT == 2);
    }
    if (j == &spare.job) {
        return 30 + (MUTANT == 3);
    }
    return fallback;
}
