/* The shape of trezor-crypto's memzero (crypto/memzero.c): a sanitizer feature query whose
   branch does work the build without it does not. */
typedef unsigned int size_t;
void *memset(void *, int, size_t);
void explicit_bzero(void *, size_t);
void memzero(void *const pnt, const size_t len) {
  explicit_bzero(pnt, len);
#if defined(__has_feature)
#if __has_feature(memory_sanitizer)
  memset(pnt, 0, len);
#endif
#endif
}
