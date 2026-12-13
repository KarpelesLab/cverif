#include "compat.h"

int run_double(struct job *j) {
    return j->id * 2;
}

const struct job doubler = {21, run_double};
const struct schedule queue = {2, {{0, 0}, {22, run_double}}};
const union holder spare = {{23, run_double}};
