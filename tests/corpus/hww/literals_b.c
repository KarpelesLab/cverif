/* A string literal of which another unit has a longer one with the same first bytes, up to
   its terminator (KeepKey's zx_isZxApproveLiquid): the binary passes its own copy.  Equal
   literals may be one object or two (C11 6.4.5p7): GCC computes their comparison as 1 and
   keeps neither, so the image does not show which they are. */
typedef unsigned int size_t;
int memcmp(const void *, const void *, size_t);
int is_approve(const unsigned char *d) {
  if (memcmp(d, "\x09\x5e\xa7\xb3", 4) == 0) return 1;
  return 0;
}
int same(void) { return "abc" == "abc"; }
