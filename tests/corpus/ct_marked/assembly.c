/* A function marked constant time that is written in assembly: its instructions are
 * compared with that text, and nothing checks their timing. */
#include "cverif.h"
#include <stdint.h>

CT __attribute__((naked)) uint32_t naked_mix(SECRET uint32_t k) {
    __asm__("adds r0, #1\n bx lr");
}

CT uint32_t plain_mix(SECRET uint32_t k) {
    return k + 3;
}
