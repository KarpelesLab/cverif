/* A call of the function of external linkage `die`, which no unit here defines, and what
   the function does after it: ext_old.c does something else.  stop_a.c has a static `die`
   that does not return. */
extern void die(volatile unsigned *status, unsigned code);

unsigned after_e(volatile unsigned *status, unsigned x)
{
    die(status, x);
    return x + 8;
}
