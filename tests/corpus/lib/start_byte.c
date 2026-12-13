/* The section starts with a byte. Its end is word-aligned by start.ld. */
unsigned char flag = 42;
extern unsigned _sidata, _sdata, _edata;

void Reset_Handler(void) {
    unsigned *src = &_sidata;
    for (unsigned *dst = &_sdata; dst < &_edata; ++dst) {
#if MUTANT
        *dst = *src++ + 1;
#else
        *dst = *src++;
#endif
    }
}
