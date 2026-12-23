/* Library routines of an image, in place of the C library's and without their source for
   the verifier: right, or (WRONG) not what their names promise. */
typedef unsigned int size_t;
#ifndef WRONG
#define WRONG 0
#endif

/* WRONG: the terminator is counted where there is one below the bound. */
size_t strnlen(const char *s, size_t n) {
  size_t i = 0;
  while (i < n && s[i]) i++;
#if WRONG
  if (i < n) i++;
#endif
  return i;
}
