/* A static function that does not return, defined in a header: a function of every unit
   that includes it, each with code of its own (halt_a.c, halt_b.c). */
static void halt(volatile unsigned *status, unsigned code) __attribute__((noreturn, noinline));

static void halt(volatile unsigned *status, unsigned code)
{
    *status = code;
    for (;;) {
    }
}
