/* Issue #84: a library string copy or formatting call (strcpy, strncpy, strcat, strncat,
   sprintf, snprintf) into a local whose address does not otherwise escape writes nothing
   outside that local, so global memory is as it was after it: the compiler loads a global
   once and tests the register on both sides of the calls (KeepKey's dsConfirm).

   Built with -DMUTANT=n and checked against the source as below (MUTANT=0): 1 stores to
   the global between the two tests; 2 keeps a global across a format with %n, which writes
   it; 3 keeps a byte of a global array across a copy into it; 4 keeps a value read through
   a pointer across a copy into a local whose address was stored in a global (the pointer
   may point into it); 5 keeps a byte at the destination of a sprintf across it. */
typedef unsigned int size_t;
size_t strlen(const char *);
char *strcpy(char *, const char *);
char *strncpy(char *, const char *, size_t);
char *strcat(char *, const char *);
char *strncat(char *, const char *, size_t);
int sprintf(char *, const char *, ...);
int snprintf(char *, size_t, const char *, ...);
int confirm(const char *a, const char *b, const char *c);
void touch(void);

static const char *dsversion, *dschainId;
int counter;

void set_names(const char *v, const char *c) {
  dsversion = v;
  dschainId = c;
}

/* The shape of KeepKey's dsConfirm. */
int ds_confirm(const char *name) {
  char version[11] = {0};
  char title[64] = {0};
  char chainStr[33] = {0};
  int r = 0;
  if (dsversion != 0)
    strncpy(version, dsversion, 10);
  if (dschainId != 0)
    r = 1;
  strncpy(title, name, 40);
  if (dsversion != 0) {
    strncat(title, " Ver: ", 63 - strlen(title));
    strncat(title, version, 63 - strlen(title));
  }
#if MUTANT == 1
  dschainId = 0;
#endif
  if (dschainId != 0)
    snprintf(chainStr, 32, "chain %s,  ", dschainId);
  return confirm(title, chainStr, version) + r;
}

/* strcpy and strcat into a local, then the global tested again. */
int cpy_cat(const char *a, const char *b) {
  char buf[48];
  int r = 0;
  if (dschainId != 0)
    r = 2;
  strcpy(buf, a);
  strcat(buf, b);
  if (dschainId != 0)
    sprintf(buf + 20, "%d", 5);
  return confirm(buf, 0, 0) + r;
}

/* %n writes through its argument: the call may change the global. */
int with_n(void) {
  char buf[16];
  int r = counter;
  snprintf(buf, sizeof buf, "ab%n", &counter);
#if MUTANT == 2
  return confirm(buf, 0, 0) + r + r;
#else
  return confirm(buf, 0, 0) + r + counter;
#endif
}

/* A copy into global memory changes it. */
char gbuf[16];
int into_global(const char *a) {
  int c = gbuf[0];
  strcpy(gbuf, a);
#if MUTANT == 3
  return c + c;
#else
  return c + gbuf[0];
#endif
}

/* A local whose address is in global memory may be what another pointer points to (touch
   may have copied gp to gq). */
char *gp;
char *gq;
int escaped_local(const char *a) {
  char buf[16];
  gp = buf;
  touch();
  int x = *gq;
  strcpy(buf, a);
#if MUTANT == 4
  return confirm(buf, 0, 0) + x + x;
#else
  return confirm(buf, 0, 0) + x + *gq;
#endif
}

/* A sprintf into part of a local: the bytes below its destination keep their values, those
   from it on are what it wrote. */
int dst_bytes(int n) {
  char buf[16];
  buf[0] = 7;
  buf[5] = 1;
  sprintf(buf + 4, "%d", n);
#if MUTANT == 5
  return buf[0] + 1;
#else
  return buf[0] + buf[5];
#endif
}
