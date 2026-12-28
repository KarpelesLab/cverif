#include <stdint.h>
struct desc { uint8_t *sod; };
struct driver { struct desc *ls_fs; uint8_t state; uint8_t ctrl_size; };
static struct driver drv;
void enable(void);
int start(struct desc *d)
{
    if (drv.state >= 2)
        return -4;
    if (!d)
        return -9;
    drv.ls_fs = d;
    drv.ctrl_size = d->sod[7];
    drv.state = 2;
    enable();
    return 0;
}
void enable(void) { }
void *handle(void) { return &drv; }
int main(void) { return 0; }
