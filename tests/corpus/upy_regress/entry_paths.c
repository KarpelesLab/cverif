/* Every combination of flags can reach the loop. The changed call is
   on the last path, when all eight tests have failed. */
extern void put(unsigned);

void process(unsigned flags, unsigned n) {
    if (flags & 1) put(1);
    if (flags & 2) put(2);
    if (flags & 4) put(4);
    if (flags & 8) put(8);
    if (flags & 16) put(16);
    if (flags & 32) put(32);
    if (flags & 64) put(64);
    if (flags & 128) put(128);
    if ((flags & 255) == 0) {
#if MUTANT
        put(1000);
#else
        put(0);
#endif
    }
    for (unsigned i = 0; i < n; i++) {
        put(i);
    }
}
