/* Library routines of an image, in place of the C library's and without their source for
   the verifier: right, or (WRONG) not what their names promise. */
typedef unsigned int size_t;
#ifndef WRONG
#define WRONG 0
#endif

/* WRONG=1: the terminator is counted where there is one below the bound. */
size_t strnlen(const char *s, size_t n) {
  size_t i = 0;
  while (i < n && s[i]) i++;
#if WRONG == 1
  if (i < n) i++;
#endif
  return i;
}

/* WRONG=3: the terminator is counted. */
size_t strlen(const char *s) {
  size_t i = 0;
  while (s[i]) i++;
#if WRONG == 3
  i++;
#endif
  return i;
}

/* WRONG=2: the terminator is not copied. */
char *strcpy(char *d, const char *s) {
  size_t i = 0;
  for (; s[i]; i++) d[i] = s[i];
#if WRONG != 2
  d[i] = 0;
#endif
  return d;
}

/* WRONG=4: the terminator is not stored. */
char *strcat(char *d, const char *s) {
  size_t n = 0;
  while (d[n]) n++;
  size_t i = 0;
  for (; s[i]; i++) d[n + i] = s[i];
#if WRONG != 4
  d[n + i] = 0;
#endif
  return d;
}

void *memcpy(void *d, const void *s, size_t n) {
  for (size_t i = 0; i < n; i++) ((char *)d)[i] = ((const char *)s)[i];
  return d;
}
