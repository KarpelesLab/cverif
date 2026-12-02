#include "board.h"

uint32_t g_ticks;
#if MUTANT == 3
int g_level = 4;
#else
int g_level = 3;
#endif
static int counter = 7;
static const int scale_table[4] = {1, 10, 100, 1000};

const char *const g_names[3] = {"idle", "busy", "error"};

static int clamp(int v) {
    if (v < -50)
        return -50;
    if (v > 50)
        return 50;
    return v;
}

int app_scale(int v) { return v * scale_table[g_level & 3]; }

const char *app_name(unsigned i) { return i < 3 ? g_names[i] : "unknown"; }

const char *app_version(void) { return "fw 1.0"; }

int app_step(int input) {
    static unsigned calls;
    calls++;
    counter += clamp(input);
    if (counter > 1000) {
        counter = 0;
        uart_puts("wrap");
    }
    return counter + (int)(calls & 1);
}

int main(void) {
    uart_puts("boot ");
    uart_puts(app_version());
    for (;;) {
        int b = ring_pop(&g_rx);
        if (b >= 0) {
            uart_puts(app_name((unsigned)b & 3));
            uart_report(app_scale(app_step(b)) + crc8_byte(0, (uint8_t)b));
        }
    }
}
