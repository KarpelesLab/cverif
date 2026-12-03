#include "board.h"

struct ring g_rx;

unsigned ring_count(const struct ring *r) { return (uint8_t)(r->head - r->tail) & 15u; }

int ring_push(struct ring *r, uint8_t b) {
    uint8_t next = (r->head + 1) & 15;
    if (next == r->tail)
        return -1;
    r->buf[r->head] = b;
    r->head = next;
    return 0;
}

int ring_pop(struct ring *r) {
#if MUTANT == 6
    /* One changed condition, and a longer function: everything after it moves. */
    if (r->head == r->tail || r->head == (uint8_t)(r->tail + 1))
#else
    if (r->head == r->tail)
#endif
        return -1;
    int b = r->buf[r->tail];
    r->tail = (r->tail + 1) & 15;
    return b;
}

unsigned ring_pushed(void) {
    /* A second function-local static with the same name as one in app.c. */
    static unsigned calls;
    return ++calls;
}
