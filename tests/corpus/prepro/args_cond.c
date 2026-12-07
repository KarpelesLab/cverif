/* Issue #100: conditional directives among the arguments of a function-like macro, the
   conditional opened there closed after the call (as in the STM32 HAL's MODIFY_REG calls). */
#define WRITE(reg, val) ((reg) = (val))

void set(volatile unsigned *reg, unsigned a, unsigned b)
{
  WRITE(*reg, (a |
#if defined(WITH_B)
               (b << 4)));
#else
               0));
#endif
}

#if 1
void set2(volatile unsigned *reg, unsigned a, unsigned b)
{
  WRITE(*reg, (a
#ifdef WITH_B
               | (b << 8)
#endif
               ));
}
#endif

unsigned g(unsigned a) { return a; }
