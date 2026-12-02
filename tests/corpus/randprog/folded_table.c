/* Found by random testing: a constant table of pointers to static functions, called with a
 * constant index.  The compiler inlines the handlers and removes both the table and the
 * functions, so cverif had neither the table's contents nor the functions' addresses and took
 * the call for one through an unknown pointer. */
#include <stdint.h>

int32_t g_state;

static int32_t on_idle(int32_t x) { return g_state + x; }
static int32_t on_run(int32_t x) {
    g_state = x;
    return 1;
}

static int32_t (*const handlers[2])(int32_t) = {on_idle, on_run};

int32_t dispatch_idle(int32_t x) { return handlers[0](x); }

int32_t dispatch_run(int32_t x) { return handlers[1](x) + handlers[0](2); }
