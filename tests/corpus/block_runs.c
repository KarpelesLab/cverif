/* The scan of a heap's allocation table, modelled on MicroPython's `gc_info`, on its own (the
   globals of a larger file cost the step budget it needs).  Each MUTANT changes the binary. */
#include <stddef.h>

/* A `switch` over the kind of each block, then the kind of the next one read to close a run.
   gcc threads the jumps from the end of the body into the arms, so that the loop head has
   copies that the binary reaches only after branches of its own once the source is back at
   its head. */
typedef struct {
    size_t total, used, free, max_free, num_1block, num_2block, max_block;
} heap_info_t;

typedef struct {
    unsigned char *atb;
    size_t atb_len;
    unsigned char *pool_start;
    unsigned char *pool_end;
} heap_area_t;

struct {
    int lock;
    heap_area_t area;
} heap_state;

#define RUN_KIND(a, b) (((a)->atb[(b) / 4] >> (((b) & 3) * 2)) & 3)

void block_runs(heap_info_t *info) {
    info->total = 0;
    info->used = 0;
    info->free = 0;
    info->max_free = 0;
    info->num_1block = 0;
    info->num_2block = 0;
    info->max_block = 0;
    for (heap_area_t *area = &heap_state.area; area != NULL; area = NULL) {
        int finish = 0;
        info->total += area->pool_end - area->pool_start;
        for (size_t block = 0, len = 0, len_free = 0; !finish;) {
            size_t kind = RUN_KIND(area, block);
            switch (kind) {
                case 0:
                    info->free += 1;
                    len_free += 1;
                    len = 0;
                    break;
                case 1:
                    info->used += 1;
                    len = 1;
                    break;
                case 2:
                    info->used += 1;
#if MUTANT == 1
                    len += 2;
#else
                    len += 1;
#endif
                    break;
                case 3:
                    break;
            }
            block++;
            finish = (block == area->atb_len * 4);
            if (!finish) {
                kind = RUN_KIND(area, block);
            }
            if (finish || kind == 0 || kind == 1) {
                if (len == 1) {
                    info->num_1block += 1;
#if MUTANT == 2
                } else if (len == 3) {
#else
                } else if (len == 2) {
#endif
                    info->num_2block += 1;
                }
                if (len > info->max_block) {
                    info->max_block = len;
                }
#if MUTANT == 3
                if (finish || kind == 0) {
#else
                if (finish || kind == 1) {
#endif
                    if (len_free > info->max_free) {
                        info->max_free = len_free;
                    }
                    len_free = 0;
                }
            }
        }
    }
    info->used *= 16;
    info->free *= 16;
}
