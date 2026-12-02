/* A small firmware used by the whole-image tests: several translation units, a vector
 * table, initialised data that startup code copies from flash to RAM, and a linker script. */
#ifndef BOARD_H
#define BOARD_H
#include <stdint.h>

#ifndef MUTANT
#define MUTANT 0
#endif

#define UART_DR (*(volatile uint32_t *)0x40004000u)
#define UART_SR (*(volatile uint32_t *)0x40004004u)
#define UART_SR_TXE 0x80u

struct ring {
    uint8_t buf[16];
    uint8_t head, tail;
};

extern uint32_t g_ticks;
extern struct ring g_rx;
extern const char *const g_names[3];
extern int g_level;

void uart_putc(char c);
void uart_puts(const char *s);
int uart_report(int v);

uint8_t crc8(const uint8_t *p, unsigned n);
uint8_t crc8_byte(uint8_t crc, uint8_t b);

int ring_push(struct ring *r, uint8_t b);
int ring_pop(struct ring *r);
unsigned ring_count(const struct ring *r);
unsigned ring_pushed(void);

int app_step(int input);
const char *app_name(unsigned i);
const char *app_version(void);
int app_scale(int v);
int main(void);

extern const char g_banner[];
const char *str_ready(void);
const char *str_tail(void);
const char *str_full(void);
int str_pick(unsigned i);
const char *str_entry(unsigned i);
int str_value(unsigned i);
char str_banner(unsigned i);
void str_say(void);

void Reset_Handler(void);
void Default_Handler(void);
void SysTick_Handler(void);
void UART_Handler(void);
#endif
