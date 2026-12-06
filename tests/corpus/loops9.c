/* Loops whose cut points were paired with the wrong loops, or whose relation was not found:
   each function is modelled on one of MicroPython's.  Each MUTANT changes one function of the
   binary. */
#include <stddef.h>
#include <stdint.h>

typedef unsigned char byte;

#define BYTES_PER_BLOCK 16
#define STACK_SIZE 64
#define AT_HEAD 1
#define AT_TAIL 2
#define AT_MARK 3
#define BLOCK_SHIFT(block) (2 * ((block) & 3))
#define KIND(area, block) (((area)->table[(block) / 4] >> BLOCK_SHIFT(block)) & 3)
#define HEAD_TO_MARK(area, block) do { (area)->table[(block) / 4] |= (AT_MARK << BLOCK_SHIFT(block)); } while (0)
#define BLOCK_FROM_PTR(area, ptr) (((uintptr_t)(ptr) - (uintptr_t)(area)->pool) / BYTES_PER_BLOCK)
#define PTR_FROM_BLOCK(area, block) (((block) * BYTES_PER_BLOCK + (uintptr_t)(area)->pool))
#define VERIFY_PTR(ptr) (((uintptr_t)(ptr) & (BYTES_PER_BLOCK - 1)) == 0 \
    && (ptr) >= (void *)mem.area.pool && (ptr) < (void *)mem.area.pool_end)

struct area {
    byte *table;
    byte *pool;
    byte *pool_end;
};

struct mem {
    struct area area;
    int overflow;
    size_t stack[STACK_SIZE];
};

struct mem mem;

/* gc_mark_subtree: a worklist loop around a loop that counts the blocks of a chain and one
   that scans them.  The path explored leaves the worklist loop at its first test, so the
   binary never jumps back to its head there: the outer loop takes the address of the count
   loop, and each inner loop that of the next, unless the inner loops choose first. */
void mark_subtree(size_t block) {
    size_t sp = 0;
    for (;;) {
        struct area *area = &mem.area;
        size_t n_blocks = 0;
        do {
            n_blocks += 1;
#if MUTANT == 3
        } while (KIND(area, block + n_blocks) == AT_MARK);
#else
        } while (KIND(area, block + n_blocks) == AT_TAIL);
#endif
        void **ptrs = (void **)PTR_FROM_BLOCK(area, block);
        for (size_t i = n_blocks * BYTES_PER_BLOCK / sizeof(void *); i > 0; i--, ptrs++) {
            void *ptr = *ptrs;
            if (!VERIFY_PTR(ptr)) {
                continue;
            }
            size_t ptr_block = BLOCK_FROM_PTR(area, ptr);
            if (KIND(area, ptr_block) != AT_HEAD) {
                continue;
            }
#if MUTANT == 1
            area->table[ptr_block / 4] |= (AT_HEAD << BLOCK_SHIFT(ptr_block));
#else
            HEAD_TO_MARK(area, ptr_block);
#endif
            if (sp < STACK_SIZE) {
#if MUTANT == 2
                mem.stack[sp] = ptr_block + 1;
#else
                mem.stack[sp] = ptr_block;
#endif
                sp += 1;
            } else {
                mem.overflow = 1;
            }
        }
        if (sp == 0) {
            break;
        }
        sp -= 1;
        block = mem.stack[sp];
    }
}

typedef struct {
    void *data;
    void (*print_strn)(void *data, const char *str, size_t len);
} print_t;

static const char pad_spaces[] = "                ";

/* mp_print_strn: the padding after the string is half of it, which the binary computes with
   shifts where the source divides, and keeps in its frame across the loop that prints the
   padding before the string.  The relation is asked of a solver, one ask per source variable
   for each location, and the frame cells the prologue saved the callee-saved registers in,
   which no source variable is equal to, took all the asks before that cell's turn. */
int print_padded(const print_t *print, const char *str, size_t len, unsigned int flags, int width) {
    int left_pad = 0;
    int right_pad = 0;
    int pad = width - len;
    int total = 0;
    if (flags & 1) {
        left_pad = pad / 2;
#if MUTANT == 4
        right_pad = pad - left_pad + 1;
#else
        right_pad = pad - left_pad;
#endif
    } else if (flags & 2) {
        right_pad = pad;
    } else {
        left_pad = pad;
    }
    if (left_pad > 0) {
        total += left_pad;
        while (left_pad > 0) {
            int p = left_pad;
#if MUTANT == 5
            if (p >= 16) {
                p = 15;
            }
#else
            if (p > 16) {
                p = 16;
            }
#endif
            print->print_strn(print->data, pad_spaces, p);
            left_pad -= p;
        }
    }
    if (len) {
        print->print_strn(print->data, str, len);
        total += len;
    }
    if (right_pad > 0) {
        print->print_strn(print->data, pad_spaces, right_pad > 16 ? 16 : right_pad);
        total += right_pad;
    }
    return total;
}
