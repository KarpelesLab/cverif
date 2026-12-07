/* Constant tables of pointers to peripheral registers, `volatile uint32_t *const t[]`: the
 * table is an ordinary constant object (only what its elements point to is volatile).  It
 * was taken for a volatile object, whose bytes in the image are not trusted, and code that
 * reads the table from memory on every use (GCC and clang at -O0, clang -O1) was reported
 * to omit the source's access to the register (a false difference).
 * MUTANT=1 writes the next register in a loop, MUTANT=2 reads another register,
 * MUTANT=3 gives the binary's table another register, MUTANT=4 writes another value,
 * MUTANT=5 reads the wrong element of the table, MUTANT=6 reads another word of a
 * constant volatile object, MUTANT=7 reads the volatile table's register twice. */
typedef unsigned int uint32_t;

volatile uint32_t *const regs[] = {
    (volatile uint32_t *)0x5002201c,
    (volatile uint32_t *)0x50022010,
#if MUTANT == 3
    (volatile uint32_t *)0x50022014,
#else
    (volatile uint32_t *)0x5002200c,
#endif
};
volatile uint32_t *const one_reg[] = {(volatile uint32_t *)0x50022004};
/* Volatile itself: read again on every access, its bytes not trusted. */
const volatile uint32_t cfg[2] = {1, 2};
volatile uint32_t *const volatile vtab[] = {(volatile uint32_t *)0x50022008};

void write_all(uint32_t v) {
  for (unsigned i = 0; i < 3; i++)
#if MUTANT == 4
    *regs[i] = v + 1;
#else
    *regs[i] = v;
#endif
}

void write_two(uint32_t v) {
  for (unsigned i = 0; i < 2; i++)
#if MUTANT == 1
    *regs[i + 1] = v;
#else
    *regs[i] = v;
#endif
}

void write_at(uint32_t v, unsigned i) {
  if (i < 3)
    *regs[i] = v;
}

uint32_t read_first(void) {
#if MUTANT == 2
  return *(volatile uint32_t *)0x50022008;
#else
  return *one_reg[0];
#endif
}

uint32_t read_sum(void) {
#if MUTANT == 5
  return *regs[0] + *regs[1];
#else
  return *regs[0] + *regs[2];
#endif
}

uint32_t read_cfg(void) {
#if MUTANT == 6
  return cfg[0];
#else
  return cfg[1];
#endif
}

uint32_t read_vtab(void) {
#if MUTANT == 7
  (void)*vtab[0];
#endif
  return *vtab[0];
}
