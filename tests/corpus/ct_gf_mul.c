/* Constant-time verification corpus (tests/ct.rs, `exploding_paths_*`, issue #210): GHASH's
 * bitwise multiplication (trezor-crypto's `aes/gf128mul.c`), which branches on every bit of
 * the secret operand.  Its source forks 8 times per byte on secrets, so no path through it
 * ends within any limit; the branches on secrets must still be found on the path prefixes
 * explored. */
#include <stdint.h>
#include "cverif.h"

void *memcpy(void *, const void *, __SIZE_TYPE__);
void *memset(void *, int, __SIZE_TYPE__);

typedef uint8_t gf_t[16];

static void xor_block(uint8_t *r, const uint8_t *a, const uint8_t *b) {
  for (int i = 0; i < 16; i++) r[i] = a[i] ^ b[i];
}

/* Multiply by x, bit-reflected (GHASH). */
static void mulx1(uint8_t *r, const uint8_t *x) {
  uint8_t c = x[15] & 1;
  for (int i = 15; i > 0; i--) r[i] = (uint8_t)((x[i] >> 1) | (x[i - 1] << 7));
  r[0] = (uint8_t)((x[0] >> 1) ^ (c ? 0xe1 : 0));
}

static void mulx8(uint8_t *a) {
  for (int k = 0; k < 8; k++) mulx1(a, a);
}

CT void leak_gf_mul(gf_t a, const uint8_t *SECRET b) {
  gf_t p[8];
  memcpy(p[0], a, 16);
  for (int i = 0; i < 7; ++i) mulx1(p[i + 1], p[i]);
  const uint8_t *q = (a == b) ? p[0] : b;
  memset(a, 0, 16);
  for (int i = 15;;) {
    uint8_t ch = q[i];
    if (ch & 0x80) xor_block(a, a, p[0]);
    if (ch & 0x40) xor_block(a, a, p[1]);
    if (ch & 0x20) xor_block(a, a, p[2]);
    if (ch & 0x10) xor_block(a, a, p[3]);
    if (ch & 0x08) xor_block(a, a, p[4]);
    if (ch & 0x04) xor_block(a, a, p[5]);
    if (ch & 0x02) xor_block(a, a, p[6]);
    if (ch & 0x01) xor_block(a, a, p[7]);
    if (!i--) break;
    mulx8(a);
  }
}
