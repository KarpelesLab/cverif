/* A compound literal in a function lives until its enclosing block ends (C11 6.5.2.5p5),
 * and a library function that writes no memory keeps no pointer it is given (#48, Trezor's
 * `parse_boardloader_capabilities`).  MUTANT=N is the source of a binary that ends the
 * literal of function mN too early: a callee that can still reach it finds it gone. */
typedef unsigned char uint8_t;
typedef unsigned int size_t;
extern int memcmp(const void *, const void *, size_t);
extern int check(const void *);
extern void keep(const void *);
extern int mpu_reconfig(int);
extern void mpu_restore(int);
extern void other(void);
const uint8_t *g;

/* The header check: the literal is dead after the `if`, and memcmp did not keep it. */
void a1(const uint8_t *pos) {
  int m = mpu_reconfig(3);
  if (memcmp(pos, (const uint8_t[]){'T', 'R', 'Z', 'C'}, 4) != 0) {
    mpu_restore(m);
    return;
  }
  other();
  mpu_restore(m);
}

/* A callee that may keep the pointer: dead after the `if` all the same. */
void a2(void) {
  int m = mpu_reconfig(3);
  if (check((const uint8_t[]){'T', 'R', 'Z', 'C'}) != 0)
    return;
  mpu_restore(m);
}

/* check may keep the pointer: the literal lives on in the branch. */
void m1(void) {
  int m = mpu_reconfig(3);
#if MUTANT == 1
  int r;
  { r = check((const uint8_t[]){'T', 'R', 'Z', 'C'}); }
  if (r) {
#else
  if (check((const uint8_t[]){'T', 'R', 'Z', 'C'})) {
#endif
    mpu_restore(m);
    return;
  }
  mpu_restore(m + 1);
}

/* memcmp keeps nothing, but g holds the literal's address in the branch. */
void m2(const uint8_t *pos) {
  int m = mpu_reconfig(3);
#if MUTANT == 2
  int r;
  { g = (const uint8_t[]){'T', 'R', 'Z', 'C'}; r = memcmp(pos, g, 4); }
  if (r) {
#else
  if (memcmp(pos, g = (const uint8_t[]){'T', 'R', 'Z', 'C'}, 4)) {
#endif
    mpu_restore(m);
  }
}

/* As m2 at -O2 and with clang, where the memcmp is expanded inline (#55): pos may point at g,
 * which then holds the literal's address, and the binary reads back the address it gave the
 * literal.  MUTANT=4 compares with another literal, MUTANT=5 leaves g as it was. */
void m4(const uint8_t *pos) {
  int m = mpu_reconfig(3);
#if MUTANT == 4
  if (memcmp(pos, g = (const uint8_t[]){'T', 'R', 'Z', 'D'}, 4))
#elif MUTANT == 5
  if (memcmp(pos, (const uint8_t[]){'T', 'R', 'Z', 'C'}, 4))
#else
  if (memcmp(pos, g = (const uint8_t[]){'T', 'R', 'Z', 'C'}, 4))
#endif
    mpu_restore(m);
}

/* The same without memcmp: a local array's address in g, a byte read through pos.  MUTANT=6
 * leaves g as it was, MUTANT=7 reads another byte of the literal. */
void m5(const uint8_t *pos) {
  int m = mpu_reconfig(3);
#if MUTANT == 6
  if ((const uint8_t[]){'T', 'R', 'Z', 'C'}[1] == pos[0])
#elif MUTANT == 7
  if ((g = (const uint8_t[]){'T', 'R', 'Z', 'C'})[2] == pos[0])
#else
  if ((g = (const uint8_t[]){'T', 'R', 'Z', 'C'})[1] == pos[0])
#endif
    mpu_restore(m);
}

/* A literal of an expression statement lives until its block ends. */
void m3(void) {
  const uint8_t *p;
  int m = mpu_reconfig(3);
#if MUTANT == 3
  { p = (const uint8_t[]){'T', 'R', 'Z', 'C'}; keep(p); }
#else
  p = (const uint8_t[]){'T', 'R', 'Z', 'C'};
  keep(p);
#endif
  mpu_restore(m);
}
