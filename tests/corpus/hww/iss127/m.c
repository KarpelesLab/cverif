/* m.c */
#include <stdint.h>
#include <stddef.h>
typedef unsigned char ed25519_public_key[32];
uint32_t check_sig(const uint8_t *hdr, uint8_t key_m, uint8_t key_n, const uint8_t *const *keys);
int ed25519_cosi_combine_publickeys(ed25519_public_key res, const ed25519_public_key *pks, size_t n) {
  unsigned char acc = 0;
  for (size_t i = 0; i < n; i++)
    for (int j = 0; j < 32; j++) acc ^= pks[i][j];
  res[0] = acc;
  return acc == 0;
}
static const uint8_t k[32];
static const uint8_t *const pubs[3] = {k, k, k};
static uint8_t hdr[1024];
int main(void) { return (int)check_sig(hdr, 2, 3, pubs); }
uintptr_t __stack_chk_guard = 0x12345678;
void __stack_chk_fail(void) { for (;;); }
