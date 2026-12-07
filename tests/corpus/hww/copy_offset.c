/* KeepKey's address_to_script_pubkey (issue #81): a copy out of a local array at an offset an
   opaque call returns.  Reading past the end of the array is undefined (C11 7.24.1p1), so
   the counterexamples where the offset puts the copy beyond the array are not executions. */
typedef unsigned int size_t;
typedef unsigned int uint32_t;
typedef unsigned char uint8_t;
void *memcpy(void *, const void *, size_t);

size_t plen(uint32_t t);
size_t fill(uint8_t *raw, size_t n);

int f(uint32_t t, int a, uint8_t *out, size_t *out_len, size_t size) {
  uint8_t raw[65];
  size_t n = fill(raw, sizeof(raw));
  if (n != 20 + plen(t)) return a;
  if (size < 23) return 0;
  out[0] = 0xa9;
  memcpy(out + 2, raw + plen(t), 20);
  *out_len = 23;
  return 1;
}

/* The offset is in the array whatever the call returns. */
int g(uint32_t t, uint8_t *out) {
  uint8_t raw[40];
  fill(raw, sizeof(raw));
  memcpy(out, raw + (plen(t) & 15), 20);
  return 1;
}

/* A length that is not a constant: a call the binary makes too. */
void h(uint32_t t, uint8_t *out, size_t n) {
  uint8_t raw[65];
  fill(raw, sizeof(raw));
  memcpy(out, raw + plen(t), n);
}
