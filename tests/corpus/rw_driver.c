/* Memory-mapped peripheral drivers: UART, SPI, GPIO, a timer, and an interrupt handler. */
#include "rw_common.h"

typedef struct {
    volatile uint32_t DR;   /* data */
    volatile uint32_t SR;   /* status */
    volatile uint32_t CR;   /* control */
    volatile uint32_t BRR;  /* baud rate */
    uint32_t reserved[2];
    volatile uint32_t ICR;  /* interrupt clear */
} uart_regs_t;

_Static_assert(offsetof(uart_regs_t, ICR) == 0x18, "register layout");

#define UART0 ((uart_regs_t *)0x40001000u)
#define UART1 ((uart_regs_t *)0x40002000u)

#define UART_SR_RXNE BIT(0)
#define UART_SR_TXE BIT(1)
#define UART_SR_ORE BIT(3)
#define UART_CR_EN BIT(0)
#define UART_CR_RXIE BIT(4)
#define UART_CR_TXIE BIT(5)
#define UART_CR_PARITY_Pos 8
#define UART_CR_PARITY_Msk (3u << UART_CR_PARITY_Pos)

enum uart_parity { UART_PARITY_NONE = 0, UART_PARITY_EVEN = 1, UART_PARITY_ODD = 2 };

#define SYSCLK_HZ 8000000u

static uint8_t rx_last;
static uint32_t rx_errors;
static volatile uint32_t tick_count;

void uart_init(uart_regs_t *u, uint32_t baud, enum uart_parity parity) {
    u->CR = 0;
    u->BRR = (SYSCLK_HZ + baud / 2) / baud;
    u->CR = UART_CR_EN | UART_CR_RXIE | ((uint32_t)parity << UART_CR_PARITY_Pos);
}

void uart0_init_115200(void) { uart_init(UART0, 115200, UART_PARITY_NONE); }

bool uart_tx_ready(const uart_regs_t *u) { return (u->SR & UART_SR_TXE) != 0; }

bool uart_try_putc(uart_regs_t *u, uint8_t c) {
    if (!(u->SR & UART_SR_TXE))
        return false;
    u->DR = c;
    return true;
}

/* Busy-wait transmit: the loop depends on the hardware. */
void uart_putc(uart_regs_t *u, uint8_t c) {
    while (!(u->SR & UART_SR_TXE)) {
    }
    u->DR = c;
}

int uart_try_getc(uart_regs_t *u) {
    uint32_t sr = u->SR;
    if (sr & UART_SR_ORE) {
        u->ICR = UART_SR_ORE;
        rx_errors++;
    }
    if (!(sr & UART_SR_RXNE))
        return -1;
    return (int)(u->DR & 0xff);
}

void uart_set_parity(uart_regs_t *u, enum uart_parity parity) {
    uint32_t cr = u->CR;
    cr &= ~UART_CR_PARITY_Msk;
    cr |= ((uint32_t)parity << UART_CR_PARITY_Pos) & UART_CR_PARITY_Msk;
    u->CR = cr;
}

void uart_enable_tx_irq(uart_regs_t *u, bool on) {
    if (on)
        SET_BITS(u->CR, UART_CR_TXIE);
    else
        CLEAR_BITS(u->CR, UART_CR_TXIE);
}

void UART0_IRQHandler(void) {
    uint32_t sr = UART0->SR;
    if (sr & UART_SR_RXNE)
        rx_last = (uint8_t)UART0->DR;
    if (sr & UART_SR_ORE) {
        UART0->ICR = UART_SR_ORE;
        rx_errors++;
    }
}

uint8_t uart_last_rx(void) { return rx_last; }
uint32_t uart_rx_errors(void) { return rx_errors; }

/* ---- GPIO with set/clear registers ---- */

typedef struct {
    volatile uint32_t MODE;
    volatile uint32_t IN;
    volatile uint32_t OUT;
    volatile uint32_t SET;
    volatile uint32_t CLR;
} gpio_regs_t;

#define GPIOA ((gpio_regs_t *)0x40010000u)

typedef enum { GPIO_INPUT = 0, GPIO_OUTPUT = 1, GPIO_ALT = 2, GPIO_ANALOG = 3 } gpio_mode_t;

void gpio_set_mode(gpio_regs_t *g, unsigned pin, gpio_mode_t mode) {
    pin &= 15;
    uint32_t m = g->MODE;
    m &= ~(3u << (pin * 2));
    m |= (uint32_t)mode << (pin * 2);
    g->MODE = m;
}

void gpio_write(gpio_regs_t *g, unsigned pin, bool level) {
    if (level)
        g->SET = BIT(pin & 15);
    else
        g->CLR = BIT(pin & 15);
}

bool gpio_read(const gpio_regs_t *g, unsigned pin) { return (g->IN >> (pin & 15)) & 1; }
void gpio_toggle(gpio_regs_t *g, unsigned pin) { g->OUT ^= BIT(pin & 15); }
void led_on(void) { gpio_write(GPIOA, 5, true); }
void led_off(void) { gpio_write(GPIOA, 5, false); }

/* ---- SPI: one byte exchange, with a timeout ---- */

typedef struct {
    volatile uint8_t DATA;
    volatile uint8_t STATUS;
    volatile uint8_t CTRL;
} spi_regs_t;

#define SPI0 ((spi_regs_t *)0x40003000u)
#define SPI_STATUS_DONE 0x80u

int spi_xfer_poll3(uint8_t out) {
    SPI0->DATA = out;
    for (int tries = 0; tries < 3; tries++) {
        if (SPI0->STATUS & SPI_STATUS_DONE)
            return SPI0->DATA;
    }
    return -1;
}

void spi_set_clock_div(uint8_t div) { SPI0->CTRL = (uint8_t)((SPI0->CTRL & 0xf8) | (div & 7)); }

/* ---- a control register described with bit-fields ---- */

typedef union {
    uint32_t raw;
    struct {
        uint32_t enable : 1;
        uint32_t mode : 2;
        uint32_t prescale : 5;
        uint32_t : 8;
        uint32_t reload : 16;
    } f;
} timer_ctrl_t;

uint32_t timer_ctrl_make(unsigned mode, unsigned prescale, unsigned reload) {
    timer_ctrl_t c;
    c.raw = 0;
    c.f.enable = 1;
    c.f.mode = mode;
    c.f.prescale = prescale;
    c.f.reload = reload;
    return c.raw;
}

unsigned timer_ctrl_reload(uint32_t raw) {
    timer_ctrl_t c = {.raw = raw};
    return c.f.reload;
}

unsigned timer_ctrl_prescale(uint32_t raw) {
    timer_ctrl_t c;
    c.raw = raw;
    return c.f.enable ? c.f.prescale + 1u : 0u;
}

#define TIMER_CTRL (*(volatile uint32_t *)0x40004000u)
#define TIMER_COUNT (*(volatile uint32_t *)0x40004004u)

void timer_start(unsigned prescale, unsigned reload) { TIMER_CTRL = timer_ctrl_make(1, prescale, reload); }
void timer_stop(void) { TIMER_CTRL &= ~1u; }
uint32_t timer_elapsed(uint32_t since) { return TIMER_COUNT - since; }

void SysTick_Handler(void) { tick_count++; }
uint32_t millis(void) { return tick_count; }
bool timeout_expired(uint32_t start, uint32_t timeout) { return (uint32_t)(tick_count - start) >= timeout; }
