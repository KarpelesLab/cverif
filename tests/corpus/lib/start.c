/* Start-up code: copy the initialised data, clear the rest, call main.  The same thing as
   loops (the default) and as calls (-DCALLS); the compiler turns the one into the other.
   MUTANT (in the build only): 1 leaves the last word of .bss, 2 copies .data one word off. */
typedef unsigned int uint32_t;
typedef unsigned int size_t;
void *memset(void *, int, size_t);
void *memcpy(void *restrict, const void *restrict, size_t);
#ifndef MUTANT
#define MUTANT 0
#endif
extern uint32_t _sidata, _sdata, _edata, _sbss, _ebss;
int table[600] = {1, 2, 3};
int big[1500];
int main(void);

void Reset_Handler(void) {
#ifdef CALLS
    memcpy(&_sdata, &_sidata + (MUTANT == 2), (char *)&_edata - (char *)&_sdata);
    memset(&_sbss, 0, (char *)&_ebss - (char *)&_sbss - 4 * (MUTANT == 1));
#else
    for (uint32_t *src = &_sidata + (MUTANT == 2), *dst = &_sdata; dst < &_edata;)
        *dst++ = *src++;
    for (uint32_t *dst = &_sbss; dst < &_ebss - (MUTANT == 1);)
        *dst++ = 0;
#endif
    main();
    for (;;) {
    }
}

/* (Both arrays are written somewhere: neither can be taken to hold what it starts with.) */
void poke(unsigned i, int v) {
    if (i < 600) {
        big[i] = v;
        table[i] = v;
    }
}

/* (Not something the compiler can drop from the start-up code.) */
__attribute__((noinline)) int main(void) {
    *(volatile unsigned *)0x40000000 = table[1] + big[1499];
    return 0;
}
