/* A library string copy, concatenation or formatting call (strcpy, strncpy, strcat, strncat,
   sprintf, snprintf) into global memory writes only in a range of it: strncpy and snprintf
   in [dst, dst + n), the others from the destination to the end of the object the
   destination is formed from (a write past it is undefined).  What the function stored or
   loaded outside that range before the call holds its value after it: clang keeps a global
   it loaded before such a call in a register.

   Built with -DMUTANT=n and checked against the source as below (MUTANT=0).  The odd ones
   keep a value the call may change (wrong): 1 a member after the destination in its object,
   3 another object across a copy through a pointer of unknown origin, 5 a byte strncpy
   writes, 7 a byte snprintf may write, 9 a member after a sprintf's destination, 11 a value
   stored after the destination, 13 a global across a format with %n that writes it.  The
   even ones keep a value it cannot change (fine): 2 a member before the destination and
   another object, 4 a byte past the n of strncpy, 6 bytes outside the n of snprintf, 8 the
   member before a sprintf's destination, 10 a value stored before the destination, 12 a
   global across strcat and strncat into another. */
typedef unsigned int size_t;
char *strcpy(char *, const char *);
char *strncpy(char *, const char *, size_t);
char *strcat(char *, const char *);
char *strncat(char *, const char *, size_t);
int sprintf(char *, const char *, ...);
int snprintf(char *, size_t, const char *, ...);

#ifndef MUTANT
#define MUTANT 0
#endif

struct rec { unsigned head; char name[16]; unsigned tail; } rec;
unsigned other;
char buf[32];

unsigned cpy_members(const char *a) {
  unsigned h = rec.head, o = other, t = rec.tail;
  strcpy(rec.name, a);
#if MUTANT == 1
  return h + o + t + t;
#elif MUTANT == 2
  return h + o + t + rec.tail + h + o;
#else
  return h + o + t + rec.tail + rec.head + other;
#endif
}

unsigned cpy_pointer(char *p, const char *a) {
  unsigned o = other;
  strcpy(p, a);
#if MUTANT == 3
  return o + o;
#else
  return o + other;
#endif
}

unsigned ncpy_bytes(const char *a) {
  unsigned x = buf[4], y = buf[20];
  strncpy(buf, a, 8);
#if MUTANT == 5
  return x + y + x + buf[20];
#elif MUTANT == 4
  return x + y + buf[4] + y;
#else
  return x + y + buf[4] + buf[20];
#endif
}

unsigned snprintf_bytes(int v) {
  unsigned x = buf[0], y = buf[9], z = buf[12];
  snprintf(buf + 2, 8, "%d", v);
#if MUTANT == 7
  return x + y + z + x + y + buf[12];
#elif MUTANT == 6
  return x + y + z + x + buf[9] + z;
#else
  return x + y + z + buf[0] + buf[9] + buf[12];
#endif
}

unsigned sprintf_members(unsigned v) {
  unsigned h = rec.head, t = rec.tail;
  sprintf(rec.name, "%u", v);
#if MUTANT == 9
  return h + t + rec.head + t;
#elif MUTANT == 8
  return h + t + h + rec.tail;
#else
  return h + t + rec.head + rec.tail;
#endif
}

unsigned stored(unsigned v, const char *a) {
  rec.head = v;
  rec.tail = v + 1;
  strcat(rec.name, a);
#if MUTANT == 11
  return rec.head + v + 1;
#elif MUTANT == 10
  return v + rec.tail;
#else
  return rec.head + rec.tail;
#endif
}

unsigned cat_other(const char *a, const char *b) {
  unsigned o = other;
  strcat(buf, a);
  strncat(buf, b, 4);
#if MUTANT == 12
  return o + o;
#else
  return o + other;
#endif
}

unsigned with_n(int v) {
  unsigned o = other;
  sprintf(buf, "%d%n", v, (int *)&other);
#if MUTANT == 13
  return o + o;
#else
  return o + other;
#endif
}
