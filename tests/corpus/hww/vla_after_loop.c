/* Issue #127: an array of run-time size, 32 bytes an element, allocated after a loop that
   counts the bits of a mask (`sub.w r3, sp, n, lsl #5; mov sp, r3`).  The stack pointer
   stays a multiple of 8 through the loop, which does not write it, and the array's size is a
   multiple of 32, so the value written to it is aligned. */
#include <stdint.h>
#include <string.h>

typedef unsigned char key32[32];

int combine(key32 res, const key32 *pks, unsigned n);

static int popcount(uint32_t value) {
  int count = 0;
  while (value != 0) {
    if ((value & 1) != 0) {
      count++;
    }
    value >>= 1;
  }
  return count;
}

int pick_keys(uint8_t m, uint8_t n, const uint8_t *const *pub, uint8_t mask, key32 res) {
  if (m == 0 || n == 0 || m > n || n > 8) return -1;
  mask &= (uint8_t)((1u << n) - 1);
  if (popcount(mask) != m) return -1;
  key32 keys[m];
  int j = 0;
  for (int i = 0; i < n; i++) {
    if ((1u << i) & mask) {
      memcpy(keys[j], pub[i], 32);
      j++;
    }
  }
  return combine(res, keys, m);
}
