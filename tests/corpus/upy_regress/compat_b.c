#include "compat.h"

int run_double(struct job *j) {
    return j->id * 2;
}

const struct job doubler = {21, run_double};
