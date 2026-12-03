#include "acc.h"
int b1(int x) {
    return twice(x) - 1;
}
static int dead(int x) {
    return x * 5;
}
