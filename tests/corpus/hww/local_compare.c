/* Issue #222: GCC can inline both the local copy and the comparison
   before the first observable call. */
void *memcpy(void *, const void *, unsigned);
int memcmp(const void *, const void *, unsigned);
extern const unsigned char selector[4];
void err(void);

void check_selector(const unsigned char *data) {
  unsigned char buf[4];
  memcpy(buf, data, 4);
#if MUTANT == 1
  if (memcmp(buf, selector, 3) != 0)
#elif MUTANT == 2
  if (memcmp(buf, selector, 4) == 0)
#else
  if (memcmp(buf, selector, 4) != 0)
#endif
    err();
}
