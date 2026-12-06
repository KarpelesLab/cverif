/* What reads differently under __ARM_FEATURE_CMSE (Trezor's fault record, the STM32U5
 * headers' secure peripheral aliases): GCC predefines it as 1 for every ARMv8-M core and
 * as 3 with -mcmse. */
typedef struct {
  unsigned int type;
  unsigned int r0, r1, r2, r3;
#if defined(__ARM_FEATURE_CMSE)
  unsigned int sfsr, sfar;
#endif
  unsigned int pc;
} fault_t;

unsigned int fault_pc(const fault_t *f) { return f->pc; }

#if defined(__ARM_FEATURE_CMSE) && (__ARM_FEATURE_CMSE == 3)
#define PERIPH 0x50000000u
#else
#define PERIPH 0x40000000u
#endif
unsigned int periph_read(void) { return *(volatile unsigned int *)(PERIPH + 0x10); }
