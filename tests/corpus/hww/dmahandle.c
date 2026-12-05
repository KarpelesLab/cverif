/* A peripheral handle (the STM32H7 HAL's HAL_DMA_Start_IT): the registers of the stream are
 * reached through `hdma->Instance`, which the source compares with each stream's address.
 * On the path where it equals one, GCC -O2 addresses the register with that constant while
 * the source still names it `hdma->Instance->CR`. */
#include <stdint.h>
#include <stddef.h>

typedef struct {
    volatile uint32_t CR;
    volatile uint32_t NDTR;
    volatile uint32_t PAR;
    volatile uint32_t M0AR;
    volatile uint32_t M1AR;
    volatile uint32_t FCR;
} Stream;

typedef struct handle {
    void *Instance;
    uint32_t Direction;
    uint8_t Lock;
    volatile uint8_t State;
    void (*XferHalfCpltCallback)(struct handle *);
    uint32_t StreamIndex;
} Handle;

#define BASE 0x40020000u
#define S(n) ((Stream *)(BASE + 0x10u + 0x18u * (n)))
#define IS_STREAM(I) ((I) == S(0) || (I) == S(1) || (I) == S(2) || (I) == S(3))

int start_it(Handle *hdma, uint32_t src, uint32_t dst, uint32_t n)
{
    if (hdma->Lock == 1u)
        return 2;
    hdma->Lock = 1u;
    if (hdma->State != 1u) {
        hdma->Lock = 0u;
        return 2;
    }
    hdma->State = 2u;
    if (!IS_STREAM(hdma->Instance))
        return 1;
    ((Stream *)hdma->Instance)->CR &= ~1u;
#if MUTANT == 1
    /* the count goes to the first stream's register whatever the stream */
    S(0)->NDTR = n;
#else
    ((Stream *)hdma->Instance)->NDTR = n;
#endif
    if (hdma->Direction == 0x40u) {
        ((Stream *)hdma->Instance)->PAR = dst;
        ((Stream *)hdma->Instance)->M0AR = src;
    } else {
        ((Stream *)hdma->Instance)->PAR = src;
        ((Stream *)hdma->Instance)->M0AR = dst;
    }
    if (IS_STREAM(hdma->Instance)) {
        ((Stream *)hdma->Instance)->CR = (((Stream *)hdma->Instance)->CR & ~0x1eu) | 0x16u;
        if (hdma->XferHalfCpltCallback != NULL)
            ((Stream *)hdma->Instance)->CR |= 0x8u;
    }
#if MUTANT == 2
    /* one more read of the control register */
    (void)((Stream *)hdma->Instance)->CR;
#endif
    if (IS_STREAM(hdma->Instance))
        ((Stream *)hdma->Instance)->CR |= 1u;
    return 0;
}

/* A register the caller designates: each read is an access the binary must make. */
uint32_t twice(volatile uint32_t *reg)
{
#if MUTANT == 3
    uint32_t v = *reg;
    return v + v;
#else
    return *reg + *reg;
#endif
}

/* Ordinary memory read again after a store that may change it. */
uint32_t reread(Handle *h, uint32_t *q)
{
    uint32_t x = h->StreamIndex;
    *q = 7u;
#if MUTANT == 4
    return x + x;
#else
    return x + h->StreamIndex;
#endif
}
