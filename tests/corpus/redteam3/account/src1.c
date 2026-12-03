#include "acc.h"
/* Constants the linker script of a firmware puts among the code. */
const unsigned char table[8] __attribute__((section(".text.table"))) = {1, 2, 3, 4, 5, 6, 7, 8};
__attribute__((used)) const unsigned char spare[4] __attribute__((section(".text.spare"))) = {9, 8, 7, 6};
int a1(int x) {
    return twice(x) + 1;
}
int a2(int x) {
    if (FEATURE) {
        x = x * 3;
    }
    return x + 1;
}
int a3(unsigned i) {
    return table[i & 7];
}
