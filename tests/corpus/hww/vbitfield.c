/* A volatile bit-field at the end of a structure (issue #46: LVGL's lv_disp_draw_buf_t, in
   OneKey's MicroPython binding).  GCC stores to it with a byte read-modify-write (ldrb /
   bfi / strb): its 4-byte container would reach past the bit-fields' memory location.  It
   reads it through the container. */
#include <stdint.h>

typedef struct {
    void *buf1, *buf2, *buf_act;
    uint32_t size;
    volatile int flushing;
    volatile int flushing_last;
    volatile uint32_t last_area : 1; /* offset 24 */
    volatile uint32_t last_part : 1;
} draw_buf_t;

void set_area(draw_buf_t *d, int v) { d->last_area = v; }
void set_part(draw_buf_t *d, int v) { d->last_part = v; }
int get_area(draw_buf_t *d) { return d->last_area; }
void set_both(draw_buf_t *d, int a, int b) {
    d->last_area = a;
    d->last_part = b;
}
