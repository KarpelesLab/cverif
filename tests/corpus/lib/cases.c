/* Switches whose binary (cases.S) dispatches through each of libgcc's Thumb-1 switch
   dispatchers and through ARM Compiler 5's __ARM_common_switch8 (issue #118). */
int sq(unsigned x) { switch (x) { case 0: return 10; case 1: return 20; case 2: return 30; default: return -1; } }
int uq(unsigned x) { switch (x) { case 0: return 11; case 1: return 21; case 2: return 31; default: return -1; } }
int sh(unsigned x) { switch (x) { case 0: return 12; case 1: return 22; case 2: return 32; default: return -1; } }
int uh(unsigned x) { switch (x) { case 0: return 13; case 1: return 23; case 2: return 33; default: return -1; } }
int sw(unsigned x) { switch (x) { case 0: return 14; case 1: return 24; case 2: return 34; default: return -1; } }
int ac(unsigned x) { switch (x) { case 0: return 15; case 1: return 25; case 2: return 35; default: return -1; } }
void _start(void) { for (;;) {} }
