#include <stdint.h>
struct desc { uint8_t *sod; };
struct driver { struct desc *ls_fs; uint8_t state; uint8_t ctrl_size; };
static struct driver drv_b;
void enable_b(void);
int start_b(struct desc *d)
{
    if (drv_b.state >= 2)
        return -4;
    if (!d)
        return -9;
    drv_b.ls_fs = d;
    drv_b.ctrl_size = d->sod[7];
    drv_b.state = 2;
    enable_b();
    return 0;
}
void enable_b(void) { }
void *handle_b(void) { return &drv_b; }
