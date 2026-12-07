/* Consecutive switches followed by a local buffer handed to a call (issue #65): `out[1]` is
   written on one way of the `if` after the switches and left uninitialised on the other.
   The switches' ways must still be merged (13^4 ways through otherwise).  The compilers make
   tables of the switches; switch_buf.S has the function as ARM Compiler 5 compiles it, each
   switch a call of __ARM_common_switch8 (armcc_switch.S).  MUTANT selects another program
   (0: none): 1 writes `out[1]` on the way the source leaves it uninitialised (not a
   difference: the callee may not depend on those contents), 2 writes a wrong `out[1]` on the
   way that sets it, 3 passes a wrong count, 4 leaves `out[1]` uninitialised on the way the
   source writes it too. */

void send(unsigned v, unsigned n, unsigned char *p);

static unsigned map(unsigned v, unsigned *err)
{
    switch (v & 15) {
    case 0: return 3;
    case 1: return 5;
    case 2: return 7;
    case 3: return 11;
    case 4: return 13;
    case 5: return 17;
    case 6: return 19;
    case 7: return 23;
    case 8: return 29;
    case 9: return 31;
    case 10: return 37;
    case 11: return 41;
    default: *err = 1; return 0;
    }
}

#if MUTANT == 2
#define FULL 0xfe
#else
#define FULL 0xff
#endif
#if MUTANT == 3
#define TWO 3
#else
#define TWO 2
#endif

void buf(unsigned a, unsigned b, unsigned c, unsigned d)
{
    unsigned char out[2];
    unsigned v, n, err = 0;

    v = map(a, &err);
    v += map(b, &err);
    v += map(c, &err);
    v += map(d, &err);
    if (err) {
        out[0] = 0;
#if MUTANT != 4
        out[1] = FULL; /* only on this way */
#endif
        n = TWO;
    } else {
        out[0] = (unsigned char)a;
#if MUTANT == 1
        out[1] = (unsigned char)b;
#endif
        n = 1;
    }
    send(v, n, out);
}
