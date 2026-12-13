/* These inputs reach the differences that bounded symbolic exploration
 * can miss. Inline the functions so their calls cannot be compared just
 * by matching argument values. */
#define INLINE_WITNESSES
#include "../loops4.c"
#include "../loops_dispatch.c"
#include "inputs.c"

unsigned push_operand(void) {
    static const unsigned char code[] = {16, 3, 0};
    unsigned stack[2];
    dispatch(code, 0, stack);
    return stack[1];
}

unsigned push_constant(void) {
    static const unsigned char code[] = {255, 0};
    unsigned stack[2];
    dispatch(code, 0, stack);
    return stack[1];
}

unsigned sum_long_table(void) {
    static u8 values[301];
    the_pool.table = values;
    the_pool.len = 301;
    stats_t stats;
    stats_sum(&stats);
    return stats.free;
}

void long_operand(void) {
    /* Opcode 1, first operand 3, then 30 bytes for zero, then stop. */
    static const unsigned char code[] = {
        1, 3,
        128, 128, 128, 128, 128, 128, 128, 128, 128, 128,
        128, 128, 128, 128, 128, 128, 128, 128, 128, 128,
        128, 128, 128, 128, 128, 128, 128, 128, 128, 0,
        0,
    };
    d_pairs(code);
}
