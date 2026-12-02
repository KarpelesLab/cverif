/* Volatile bit-fields in peripheral register structures.  Under the AAPCS ("Volatile
 * bit-fields - preserving number and width of container accesses") a read of a volatile
 * bit-field is one read of its container, the naturally aligned unit of the field's declared
 * type; a write is one read and one write of the container; an increment is two reads and a
 * write.  Each MUTANT value changes exactly one function; built with -DMUTANT=n and verified
 * against the unmodified source, that function must be a mismatch. */
#include <stdint.h>
#ifndef MUTANT
#define MUTANT 0
#endif

typedef struct {
    volatile uint32_t EN : 1, MODE : 3, : 4, PRESC : 8, : 16;
} CTRL_t;

typedef struct {
    volatile uint32_t DATA;
    volatile uint16_t FLAGS : 4, LEVEL : 6, : 6;
    volatile uint16_t COUNT : 12, : 4;
    volatile uint8_t A : 2, B : 6;
    volatile uint8_t C : 4;
    volatile int8_t S : 5;
    volatile _Bool BUSY : 1;
} UART_t;

typedef struct {
    volatile uint32_t CR;
    CTRL_t CCR;
    volatile int32_t OFS : 12, GAIN : 20;
} TIM_t;

#if MUTANT == 1
typedef struct {
    volatile uint8_t ON : 1, LVL : 7;
    volatile uint8_t pad[3];
} WCTRL_t;
#else
typedef struct {
    volatile uint32_t ON : 1, LVL : 7, : 24;
} WCTRL_t;
#endif

#define CTRL ((CTRL_t *)0x40001000)
#define UART ((UART_t *)0x40002000)
#define TIM ((TIM_t *)0x40003000)
#define WCTRL ((WCTRL_t *)0x40004000)
#define CTRL_REG (*(volatile uint32_t *)0x40001000)

unsigned vb_rd_en(void) { return CTRL->EN; }
unsigned vb_rd_mode(void) { return CTRL->MODE; }

/* Mutant 1: the container is a byte instead of a word. */
unsigned vb_width(void) { return WCTRL->LVL; }

/* Mutant 2: a plain store of the container, without the read. */
void vb_wr_mode(unsigned m) {
#if MUTANT == 2
    CTRL_REG = (m & 7) << 1;
#else
    CTRL->MODE = m;
#endif
}

void vb_set_en(void) { CTRL->EN = 1; }

/* Mutant 3: one read and one write instead of two reads and a write. */
void vb_inc_mode(void) {
#if MUTANT == 3
    uint32_t v = CTRL_REG;
    CTRL_REG = (v & ~0xeu) | ((v + 2) & 0xe);
#else
    CTRL->MODE++;
#endif
}

unsigned vb_post_inc(void) { return CTRL->PRESC++; }
void vb_add_presc(unsigned k) { CTRL->PRESC += k; }
void vb_or_presc(unsigned k) { CTRL->PRESC |= k; }

/* Mutant 4: the two writes to fields of one container merged into one access. */
void vb_two_fields(void) {
#if MUTANT == 4
    CTRL_REG = (CTRL_REG & ~0xfu) | 0x5;
#else
    CTRL->EN = 1;
    CTRL->MODE = 2;
#endif
}

/* Several fields of the same container in one expression: one read each. */
unsigned vb_sum_fields(void) { return CTRL->EN + CTRL->MODE + CTRL->PRESC; }
void vb_copy_field(void) { CTRL->PRESC = CTRL->MODE; }
unsigned vb_chain(unsigned v) { return CTRL->MODE = CTRL->PRESC = v; }

/* Mutant 5: the field read from the wrong bits. */
unsigned vb_rd_level(void) {
#if MUTANT == 5
    return (*(volatile uint16_t *)0x40002004 >> 5) & 0x3f;
#else
    return UART->LEVEL;
#endif
}

void vb_wr_level(unsigned v) { UART->LEVEL = v; }
unsigned vb_rd_count(void) { return UART->COUNT; }
void vb_wr_count(unsigned v) { UART->COUNT = v; }
void vb_wr_a(unsigned v) { UART->A = v; }
void vb_wr_b(unsigned v) { UART->B = v; }
unsigned vb_rd_c(void) { return UART->C; }
int vb_rd_signed(void) { return UART->S; }
void vb_wr_signed(int v) { UART->S = v; }
int vb_busy(void) { return UART->BUSY; }

/* Mutant 6: the data register written before the flag is read. */
void vb_poll_write(unsigned d) {
#if MUTANT == 6
    UART->DATA = d;
    while (UART->BUSY)
        ;
#else
    while (UART->BUSY)
        ;
    UART->DATA = d;
#endif
}

/* A structure of bit-fields nested in a peripheral structure. */
void vb_nested(unsigned m) { TIM->CCR.MODE = m; }
int vb_rd_gain(void) { return TIM->GAIN; }
void vb_wr_ofs(int v) { TIM->OFS = v; }

/* Mutant 7: through a pointer, the field written with a byte store. */
void vb_ptr_mode(CTRL_t *c, unsigned m) {
#if MUTANT == 7
    volatile uint8_t *b = (volatile uint8_t *)c;
    *b = (*b & ~0xe) | ((m & 7) << 1);
#else
    c->MODE = m;
#endif
}

unsigned vb_ptr_rd(const CTRL_t *c) { return c->PRESC; }
void vb_ptr_inc(UART_t *u) { u->COUNT++; }

/* A local copy of a register structure is ordinary memory. */
unsigned vb_local(unsigned v) {
    CTRL_t c = { 0 };
    c.MODE = v;
    c.EN = 1;
    return c.MODE + c.EN;
}

/* Read-modify-write sequences typical of drivers. */
void vb_configure(unsigned presc, int enable) {
    CTRL->EN = 0;
    CTRL->PRESC = presc;
    if (enable)
        CTRL->EN = 1;
}

unsigned vb_wait_mode(void) {
    unsigned m;
    do {
        m = CTRL->MODE;
    } while (m == 0 && CTRL->EN);
    return m;
}
