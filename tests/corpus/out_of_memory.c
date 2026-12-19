// A function whose verification takes memory and time (16384 paths, each with its own
// values of `s`), between small ones: what a run that has no more memory gives up, and
// what it goes on with (tests/out_of_memory.rs).
#include <stdint.h>

uint32_t small_before(uint32_t a, uint32_t b) {
    return a * 3 + b;
}

void heavy(uint32_t *s, const uint32_t *k, uint32_t p) {
    if (p & 1) {
        s[0] += (s[1] ^ k[0]) * 101u;
    } else {
        s[3] ^= k[1] >> 1;
    }
    if (p & 2) {
        s[1] += (s[2] ^ k[1]) * 103u;
    } else {
        s[4] ^= k[2] >> 2;
    }
    if (p & 4) {
        s[2] += (s[3] ^ k[2]) * 105u;
    } else {
        s[5] ^= k[3] >> 3;
    }
    if (p & 8) {
        s[3] += (s[4] ^ k[3]) * 107u;
    } else {
        s[6] ^= k[0] >> 4;
    }
    if (p & 16) {
        s[4] += (s[5] ^ k[0]) * 109u;
    } else {
        s[7] ^= k[1] >> 5;
    }
    if (p & 32) {
        s[5] += (s[6] ^ k[1]) * 111u;
    } else {
        s[0] ^= k[2] >> 6;
    }
    if (p & 64) {
        s[6] += (s[7] ^ k[2]) * 113u;
    } else {
        s[1] ^= k[3] >> 7;
    }
    if (p & 128) {
        s[7] += (s[0] ^ k[3]) * 115u;
    } else {
        s[2] ^= k[0] >> 1;
    }
    if (p & 256) {
        s[0] += (s[1] ^ k[0]) * 117u;
    } else {
        s[3] ^= k[1] >> 2;
    }
    if (p & 512) {
        s[1] += (s[2] ^ k[1]) * 119u;
    } else {
        s[4] ^= k[2] >> 3;
    }
    if (p & 1024) {
        s[2] += (s[3] ^ k[2]) * 121u;
    } else {
        s[5] ^= k[3] >> 4;
    }
    if (p & 2048) {
        s[3] += (s[4] ^ k[3]) * 123u;
    } else {
        s[6] ^= k[0] >> 5;
    }
    if (p & 4096) {
        s[4] += (s[5] ^ k[0]) * 125u;
    } else {
        s[7] ^= k[1] >> 6;
    }
    if (p & 8192) {
        s[5] += (s[6] ^ k[1]) * 127u;
    } else {
        s[0] ^= k[2] >> 7;
    }
}

uint32_t small_after(uint32_t a, uint32_t b) {
    return (a ^ b) + (a & b);
}
