/* The address of a register of a peripheral, `&PERIPH->REG` with the CMSIS
 * `#define PERIPH ((T *) BASE)`, in the initializer of a static object (#72, Trezor's
 * `trustzone.c` and `i2c_bus.c`): GCC folds it to the base plus the member's offset.
 * MUTANT=1 stores to another register than the table names, MUTANT=2 gives the binary's
 * table another register, MUTANT=3 writes another value through the table. */
typedef unsigned int uint32_t;

typedef struct {
  volatile uint32_t CR;
  volatile uint32_t SR;
  volatile uint32_t BANK[4];
  struct {
    volatile uint32_t LO, HI;
  } SUB;
} FLASH_TypeDef;

#define FLASH ((FLASH_TypeDef *)0x50022000)
#define RCC_APB1RSTR1 (&((FLASH_TypeDef *)0x46020C00)->SR)

/* The issue's minimal form. */
volatile uint32_t *const t[] = {&FLASH->SR};

/* Nested members, an element at a constant index, an element of a member's address. */
volatile uint32_t *const more[] = {
    &FLASH->SUB.HI, &FLASH->BANK[2], &(&FLASH->CR)[3], FLASH->BANK + 1, FLASH->BANK,
};

/* A table of structures holding such addresses, as `g_flash_regions`. */
typedef struct {
  uint32_t start, end;
  volatile uint32_t *priv;
  volatile uint32_t *sec;
} flash_region_t;

const flash_region_t regions[] = {
    {0x08000000, 0x08100000, &FLASH->BANK[0], &FLASH->SUB.LO},
#if MUTANT == 2
    {0x08100000, 0x08200000, &FLASH->BANK[2], &FLASH->SUB.HI},
#else
    {0x08100000, 0x08200000, &FLASH->BANK[1], &FLASH->SUB.HI},
#endif
};

/* Designated, as `g_i2c_bus_def`. */
typedef struct {
  FLASH_TypeDef *regs;
  volatile uint32_t *reset_reg;
  uint32_t reset_bit;
} bus_def_t;

static const bus_def_t buses[] = {
    {.regs = FLASH, .reset_reg = RCC_APB1RSTR1, .reset_bit = 1u << 21},
};

void set_first(void) {
#if MUTANT == 1
  *(volatile uint32_t *)0x50022008 = 1;
#else
  *t[0] = 1;
#endif
}

void set_more(uint32_t v, unsigned i) {
  if (i < sizeof more / sizeof more[0])
    *more[i] = v;
  *more[0] = *more[4];
}

void unsecure(unsigned i, uint32_t mask) {
  if (i < 2) {
    *regions[i].priv &= ~mask;
#if MUTANT == 3
    *regions[i].sec |= mask;
#else
    *regions[i].sec &= ~mask;
#endif
  }
}

void bus_reset(unsigned i) {
  if (i < 1) {
    *buses[i].reset_reg |= buses[i].reset_bit;
    *buses[i].reset_reg &= ~buses[i].reset_bit;
    buses[i].regs->CR = 0;
  }
}

/* GCC takes such an address for a constant wherever it wants one. */
int constant_p(void) {
  return __builtin_constant_p(&FLASH->SR) + 2 * __builtin_constant_p(FLASH->BANK + 1);
}

int offset_case(int x) {
  switch (x) {
  case (int)&((FLASH_TypeDef *)0)->SUB.HI:
    return 5;
  case (int)&((FLASH_TypeDef *)0)->BANK[1]:
    return 9;
  }
  return 0;
}
