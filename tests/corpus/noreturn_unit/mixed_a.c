/* Two functions of external linkage, each declared `noreturn` in one unit only.

   `halt` is declared so here and defined without it in mixed_b.c: this unit's compiler was
   told, and leaves out what follows the call.  `park` is defined so in mixed_b.c and
   declared without it here: this unit's compiler keeps what follows the call. */
void halt(volatile unsigned *status, unsigned code) __attribute__((noreturn));
void park(volatile unsigned *status, unsigned code);

unsigned halts(volatile unsigned *status, unsigned x)
{
    if (x > 9)
        halt(status, x);
    return x + 1;
}

unsigned parks(volatile unsigned *status, unsigned x)
{
    if (x > 9) {
        park(status, x);
        return 7;
    }
    return x + 1;
}
