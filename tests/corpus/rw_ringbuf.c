/* Ring buffer, bit arrays and a switch debouncer. */
#include "rw_common.h"

#define RB_SIZE 16u
#define RB_MASK (RB_SIZE - 1)
_Static_assert((RB_SIZE & RB_MASK) == 0, "ring size must be a power of two");

typedef struct ringbuf {
    uint8_t data[RB_SIZE];
    volatile uint16_t head; /* written by the producer */
    uint16_t tail;          /* written by the consumer */
    uint32_t overruns;
} ringbuf_t;

static ringbuf_t rx_ring;

void rb_init(ringbuf_t *rb) {
    rb->head = 0;
    rb->tail = 0;
    rb->overruns = 0;
}

ALWAYS_INLINE unsigned rb_count_(uint16_t head, uint16_t tail) { return (head - tail) & RB_MASK; }

unsigned rb_count(const ringbuf_t *rb) { return rb_count_(rb->head, rb->tail); }
unsigned rb_space(const ringbuf_t *rb) { return RB_SIZE - 1 - rb_count(rb); }
bool rb_empty(const ringbuf_t *rb) { return rb->head == rb->tail; }
bool rb_full(const ringbuf_t *rb) { return rb_count(rb) == RB_SIZE - 1; }

bool rb_put(ringbuf_t *rb, uint8_t c) {
    uint16_t head = rb->head;
    uint16_t next = (head + 1) & RB_MASK;
    if (unlikely(next == rb->tail)) {
        rb->overruns++;
        return false;
    }
    rb->data[head] = c;
    rb->head = next;
    return true;
}

int rb_get(ringbuf_t *rb) {
    uint16_t tail = rb->tail;
    if (tail == rb->head)
        return -1;
    uint8_t c = rb->data[tail & RB_MASK];
    rb->tail = (tail + 1) & RB_MASK;
    return c;
}

int rb_peek(const ringbuf_t *rb, unsigned off) {
    if (off >= rb_count(rb))
        return -1;
    return rb->data[(rb->tail + off) & RB_MASK];
}

/* Drop up to n bytes; returns how many were dropped. */
unsigned rb_skip(ringbuf_t *rb, unsigned n) {
    unsigned have = rb_count(rb);
    n = MIN(n, have);
    rb->tail = (rb->tail + n) & RB_MASK;
    return n;
}

void rx_isr_byte(uint8_t c) { (void)rb_put(&rx_ring, c); }
int rx_read(void) { return rb_get(&rx_ring); }
uint32_t rx_overruns(void) { return rx_ring.overruns; }

/* ---- bit arrays ---- */

#define BITMAP_WORDS 4
typedef struct {
    uint32_t w[BITMAP_WORDS];
} bitmap_t;

void bm_set(bitmap_t *b, unsigned i) { b->w[(i >> 5) % BITMAP_WORDS] |= BIT(i & 31); }
void bm_clear(bitmap_t *b, unsigned i) { b->w[(i >> 5) % BITMAP_WORDS] &= ~BIT(i & 31); }
void bm_toggle(bitmap_t *b, unsigned i) { b->w[(i >> 5) % BITMAP_WORDS] ^= BIT(i & 31); }
bool bm_test(const bitmap_t *b, unsigned i) { return (b->w[(i >> 5) % BITMAP_WORDS] >> (i & 31)) & 1; }

static unsigned popcount32(uint32_t v) {
    v = v - ((v >> 1) & 0x55555555u);
    v = (v & 0x33333333u) + ((v >> 2) & 0x33333333u);
    v = (v + (v >> 4)) & 0x0f0f0f0fu;
    return (v * 0x01010101u) >> 24;
}

unsigned bm_weight(const bitmap_t *b) {
    unsigned n = 0;
    for (unsigned i = 0; i < BITMAP_WORDS; i++)
        n += popcount32(b->w[i]);
    return n;
}

/* Index of the first set bit, or -1. */
int bm_first(const bitmap_t *b) {
    for (unsigned i = 0; i < BITMAP_WORDS; i++) {
        uint32_t v = b->w[i];
        if (v)
            return (int)(i * 32 + (unsigned)__builtin_ctz(v));
    }
    return -1;
}

void bm_or(bitmap_t *dst, const bitmap_t *a, const bitmap_t *b) {
    for (unsigned i = 0; i < ARRAY_SIZE(dst->w); i++)
        dst->w[i] = a->w[i] | b->w[i];
}

uint32_t field_get(uint32_t reg, unsigned shift, unsigned width) { return (reg >> (shift & 31)) & (BIT(width & 15) - 1); }
uint32_t field_set(uint32_t reg, unsigned shift, unsigned width, uint32_t v) {
    uint32_t mask = (BIT(width & 15) - 1) << (shift & 31);
    return (reg & ~mask) | ((v << (shift & 31)) & mask);
}
uint32_t rotl32(uint32_t x, unsigned n) { return (x << (n & 31)) | (x >> ((32 - n) & 31)); }
uint32_t reverse_bytes(uint32_t x) { return __builtin_bswap32(x); }
uint8_t reverse_bits8(uint8_t b) {
    b = (uint8_t)((b & 0xf0) >> 4 | (b & 0x0f) << 4);
    b = (uint8_t)((b & 0xcc) >> 2 | (b & 0x33) << 2);
    b = (uint8_t)((b & 0xaa) >> 1 | (b & 0x55) << 1);
    return b;
}

/* ---- debouncer: integrator with hysteresis ---- */

enum { DEB_MAX = 8 };
typedef struct debounce {
    uint8_t level; /* 0..DEB_MAX */
    bool state;
    uint16_t presses;
} debounce_t;

/* Feed one raw sample; returns true on a rising edge of the debounced state. */
bool debounce_sample(debounce_t *d, bool raw) {
    if (raw) {
        if (d->level < DEB_MAX)
            d->level++;
    } else if (d->level > 0) {
        d->level--;
    }
    if (!d->state && d->level == DEB_MAX) {
        d->state = true;
        d->presses++;
        return true;
    }
    if (d->state && d->level == 0)
        d->state = false;
    return false;
}

/* Shift-register debounce of 8 inputs at once. */
uint8_t debounce8(uint8_t hist[4], uint8_t raw) {
    hist[3] = hist[2];
    hist[2] = hist[1];
    hist[1] = hist[0];
    hist[0] = raw;
    return hist[0] & hist[1] & hist[2] & hist[3];
}
