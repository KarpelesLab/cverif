/* The definitions of mixed_a.c's two functions. */
void halt(volatile unsigned *status, unsigned code)
{
    *status = code;
}

__attribute__((noreturn)) void park(volatile unsigned *status, unsigned code)
{
    *status = code;
    for (;;) {
    }
}
