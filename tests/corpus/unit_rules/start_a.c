#include <stdint.h>
struct desc { uint8_t *sod; };
struct driver { struct desc *ls_fs; uint8_t state; uint8_t ctrl_size; };
static struct driver drv_a;
void enable_a(void);
int start_a(struct desc *d)
{
    if (drv_a.state >= 2)
        return -4;
    if (!d)
        return -9;
    drv_a.ls_fs = d;
    drv_a.ctrl_size = d->sod[7];
    drv_a.state = 2;
    enable_a();
    return 0;
}
void enable_a(void) { }
void *handle_a(void) { return &drv_a; }
int main(void) { return 0; }
