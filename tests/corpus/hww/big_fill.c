/* A local cleared for its initialiser with a call of memset, next to a memset, memcpy or
   memmove of a large object (#97), and what is read back after a large fill.  N is given
   with -DN=. */
#include <stdint.h>
#include <string.h>

struct engine {
    uint32_t total;
    uint32_t state[18];
};

uint8_t buffer[N];
uint8_t other[N];
void use(struct engine *e);

void run(uint32_t total)
{
    struct engine e = { .total = total };
    memset(buffer, 0xFF, sizeof buffer);
    use(&e);
}

void copy(uint32_t total)
{
    struct engine e = { .total = total };
    memcpy(buffer, other, sizeof buffer);
    use(&e);
}

void move(void)
{
    memmove(buffer, other, sizeof buffer);
}

void shift(void)
{
    memmove(buffer, buffer + 1, sizeof buffer - 1);
}

uint32_t fill_read(void)
{
    memset(buffer, 0xFF, sizeof buffer);
    return buffer[N - 1] + buffer[0];
}

#if N > 65536
uint32_t fill_var(uint32_t i)
{
    memset(buffer, 0xAB, sizeof buffer);
    return i < N ? buffer[i] : 0;
}
#endif
