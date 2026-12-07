/* Loops GCC makes calls of strlen and memset of (loop-idiom recognition), as in ST's USB
   device library (`USBD_GetLen` inlined into `USBD_GetString`).  The binaries are idiom-*.S,
   GCC 16's code for this file.
   MUTANT (of the source, against the same binaries): 1 the length loop stops at '\n';
   2 it stops after 64 bytes (strnlen); 3 the fill stores 1; 4 the fill stores the index;
   5 the fill goes up to n inclusive; 6 the words are filled with 1; 7 the index counted to
   the terminator is a byte (it wraps at 256). */
#include <stdint.h>
#include <stddef.h>
#ifndef MUTANT
#define MUTANT 0
#endif
static uint8_t USBD_GetLen(uint8_t *buf)
{
  uint8_t  len = 0U;
  uint8_t *pbuff = buf;
#if MUTANT == 1
  while (*pbuff != (uint8_t)'\n')
#elif MUTANT == 2
  while (len < 64U && *pbuff != (uint8_t)'\0')
#else
  while (*pbuff != (uint8_t)'\0')
#endif
  {
    len++;
    pbuff++;
  }
  return len;
}
void USBD_GetString(uint8_t *desc, uint8_t *unicode, uint16_t *len)
{
  uint8_t idx = 0U;
  uint8_t *pdesc;
  if (desc == NULL)
    return;
  pdesc = desc;
  *len = ((uint16_t)USBD_GetLen(pdesc) * 2U) + 2U;
  unicode[idx] = *(uint8_t *)len;
  idx++;
  unicode[idx] = 3;
  idx++;
  while (*pdesc != (uint8_t)'\0')
  {
    unicode[idx] = *pdesc;
    pdesc++;
    idx++;
    unicode[idx] = 0U;
    idx++;
  }
}
/* An index counted up to the terminator. */
size_t count(const char *s)
{
#if MUTANT == 7
  unsigned char n = 0;
#else
  size_t n = 0;
#endif
  for (; s[n]; n++)
    ;
  return n;
}
/* A pointer walked to the terminator: the length is the distance. */
int span(const char *s)
{
  const char *p = s;
  while (*p)
    p++;
  return p - s;
}
void fill(char *d, unsigned n, char v)
{
#if MUTANT == 3
  for (unsigned i = 0; i < n; i++) d[i] = 1;
#elif MUTANT == 4
  for (unsigned i = 0; i < n; i++) d[i] = (char)i;
#elif MUTANT == 5
  for (unsigned i = 0; i <= n; i++) d[i] = v;
#else
  for (unsigned i = 0; i < n; i++) d[i] = v;
#endif
}
void zero_words(uint32_t *w, int from, int to)
{
#if MUTANT == 6
  for (int i = from; i < to; i++) w[i] = 1;
#else
  for (int i = from; i < to; i++) w[i] = 0;
#endif
}
