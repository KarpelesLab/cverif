/* A program that divides (calling __aeabi_uidiv of udivsi3.S) and calls the dispatchers of
   dispatch.S, with a vector table: discovery starts from the reset vector. */
typedef unsigned int uint32_t;
extern uint32_t _estack;
int back(int x, int k);
int fwd(int x, int k);
int op_twice(int x);
int op_neg(int x);

volatile unsigned sink;

void __aeabi_idiv0(void) {
}

__attribute__((noinline)) unsigned quotient(unsigned a, unsigned b) {
    return a / b;
}

__attribute__((noinline)) int main(void) {
    sink = quotient(sink, sink + 1);
    sink = back(sink, sink & 1) + fwd(sink, sink & 2) + op_twice(sink) + op_neg(sink);
    return 0;
}

void Reset_Handler(void) {
    main();
    for (;;) {
    }
}

void Default_Handler(void) {
    for (;;) {
    }
}

__attribute__((section(".vectors"), used)) void (*const g_vectors[])(void) = {
    (void (*)(void))&_estack,
    Reset_Handler,
    Default_Handler, /* NMI */
    Default_Handler, /* HardFault */
};
