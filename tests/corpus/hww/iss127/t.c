/* t.c */
#include <stdint.h>
#include <string.h>

typedef uint32_t secbool;
#define sectrue 0xAAAAAAAAU
#define secfalse 0x00000000U
typedef unsigned char ed25519_public_key[32];

int ed25519_cosi_combine_publickeys(ed25519_public_key res,
                                    const ed25519_public_key *pks, size_t n);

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

secbool compute_pubkey(uint8_t sig_m, uint8_t sig_n,
                              const uint8_t *const *pub, uint8_t sigmask,
                              ed25519_public_key res) {
  if (0 == sig_m || 0 == sig_n) return secfalse;
  if (sig_m > sig_n) return secfalse;

  // discard bits higher than sig_n
  sigmask &= ((1 << sig_n) - 1);

  // remove if number of set bits in sigmask is not equal to sig_m
  if (popcount(sigmask) != sig_m) return secfalse;

  ed25519_public_key keys[sig_m];
  int j = 0;
  for (int i = 0; i < sig_n; i++) {
    if ((1 << i) & sigmask) {
      memcpy(keys[j], pub[i], 32);
      j++;
    }
  }

  return sectrue * (0 == ed25519_cosi_combine_publickeys(res, keys, sig_m));
}

secbool check_sig(const uint8_t *hdr, uint8_t key_m, uint8_t key_n,
                  const uint8_t *const *keys) {
  ed25519_public_key pub;
  return compute_pubkey(key_m, key_n, keys, hdr[959], pub);
}
