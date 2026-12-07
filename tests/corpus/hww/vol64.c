/* Volatile 64-bit integers (issue #73): the system timer of a hardware wallet's firmware.
   GCC makes each access one `ldrd` / `strd` where the core has them, and two word accesses
   (low then high) elsewhere; clang makes two word accesses in either order. */
#include <stdbool.h>
#include <stdint.h>

typedef struct {
  bool initialized;
  uint32_t cycles_per_ms;
  uint32_t cycles_per_us;
  volatile uint64_t cycles; /* offset 16 */
  volatile uint32_t ticks;
} systick_driver_t;

systick_driver_t g_systick;

void systick_tick(systick_driver_t *drv) {
  drv->cycles += drv->cycles_per_ms;
  drv->ticks++;
}

uint64_t systick_cycles(void) {
  systick_driver_t *drv = &g_systick;
  return drv->cycles;
}

static inline uint32_t irq_lock(void) {
  uint32_t key;
  __asm volatile("mrs %0, primask\n cpsid i" : "=r"(key) : : "memory");
  return key;
}

static inline void irq_unlock(uint32_t key) {
  __asm volatile("msr primask, %0" : : "r"(key) : "memory");
}

/* With interrupts masked: both words between the two pieces of inline asm. */
uint64_t systick_cycles_locked(void) {
  uint32_t key = irq_lock();
  uint64_t c = g_systick.cycles;
  irq_unlock(key);
  return c;
}

void systick_set(systick_driver_t *drv, uint64_t v) {
  drv->cycles = v;
}

uint64_t systick_us(void) {
  systick_driver_t *drv = &g_systick;
  if (!drv->initialized) {
    return 0;
  }
  return drv->cycles / drv->cycles_per_us;
}

volatile int64_t deadline;

bool expired(int64_t now) {
  return now >= deadline;
}

/* Not split: an atomic 64-bit access must be indivisible (these cores call
   `__atomic_load_8`), and a `double` is compared as a whole. */
uint64_t counter;

uint64_t atomic_counter(void) {
  return __atomic_load_n(&counter, __ATOMIC_RELAXED);
}

volatile double vd;

double read_double(void) {
  return vd;
}
