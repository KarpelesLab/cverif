#include "board.h"

/* The same name with different contents exists in app.c. */
static int counter = 100;

static int clamp(int v) {
    if (v < 0)
        return 0;
    if (v > 127)
        return 127;
    return v;
}

void uart_putc(char c) {
    while (!(UART_SR & UART_SR_TXE)) {
    }
    UART_DR = (uint8_t)c;
}

void uart_puts(const char *s) {
    while (*s)
        uart_putc(*s++);
}

int uart_report(int v) {
    static unsigned calls;
    calls++;
    counter += clamp(v);
    uart_putc((char)('0' + counter % 10));
    return counter;
}
