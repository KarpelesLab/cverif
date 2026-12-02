/* Objects defined in another translation unit are undefined symbols of an object file, whose
 * kind the file does not record: cverif used to treat them like functions and could not locate
 * them, so every function using one was unsupported. */
#include <stdint.h>

extern uint32_t SystemCoreClock;
extern uint8_t rx_buf[];
extern volatile uint16_t ready_flag;
extern struct cfg {
    uint16_t id;
    uint8_t mode[3];
} board_cfg;
extern int ext_hook(int);

int (*const hooks[2])(int) = {ext_hook, 0};

uint32_t clock_khz(void) { return SystemCoreClock / 1000u; }

void set_clock(uint32_t hz) {
    SystemCoreClock = hz;
    rx_buf[3] = (uint8_t)hz;
}

uint8_t rx_peek(unsigned i) { return (uint8_t)(rx_buf[i & 15] + rx_buf[20]); }

int wait_ready(void) {
    ready_flag = 1;
    return ready_flag + ext_hook(3);
}

int cfg_mode(unsigned i) { return board_cfg.id + board_cfg.mode[i % 3u]; }

int (*hook_ptr(void))(int) { return ext_hook; }
