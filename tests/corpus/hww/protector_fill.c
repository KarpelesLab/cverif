/* Fills and stores through pointers the caller passes, in functions built with a stack
 * protector (cverif issue #110): a fill may reach __stack_chk_guard, and the function's own
 * check then calls __stack_chk_fail where the guard changed, as the build means.  Nothing
 * is assumed of the guard. */
#include <stddef.h>
#include <stdint.h>

void *memset(void *d, int c, size_t n);

unsigned clear(unsigned char *buf, unsigned n)
{
    memset(buf, 0, n);
    return n;
}

/* A structure of KeepKey's size (solana_inspectTx's 0xba8 bytes), cleared through its
 * pointer. */
typedef struct {
    uint8_t data[0xba8];
} tx_t;

int inspect(tx_t *tx, uint32_t first)
{
    memset(tx, 0, sizeof(*tx));
    return tx->data[1] + (int)first;
}

void put(int *p, int x)
{
    *p = x;
}

/* Nothing it does can change the guard. */
int twice(int x)
{
    return 2 * x;
}
