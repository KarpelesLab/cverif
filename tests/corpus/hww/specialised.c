/* A static function every caller of which passes the length of an array of its own
 * (Trezor's erase_areas): GCC compiles its loops over the array as do-while loops. */
#include <stdint.h>

#define ARRAY_LENGTH(x) (sizeof(x) / sizeof((x)[0]))

typedef struct {
    const void *area;
    int mode;
} ref_t;

typedef void (*progress_t)(int, int);

extern uint32_t area_size(const void *);
extern int mpu_mode(void);
extern void mpu_reconfig(int);
extern void mpu_restore(int);
extern int erase_partial(const void *, uint32_t, uint32_t *);
extern const char A1, A2, A3, A4;

static int erase_areas(const ref_t *areas, int area_count, progress_t progress_cb)
{
    int total = 0;
    int progress = 0;
    for (int i = 0; i < area_count; i++)
        total += area_size(areas[i].area);
    int mode = mpu_mode();
#if MUTANT == 2
    for (int i = 1; i < area_count; i++) {
#else
    for (int i = 0; i < area_count; i++) {
#endif
        uint32_t erased = 0;
        mpu_reconfig(areas[i].mode);
        if (progress_cb)
            progress_cb(progress, total);
        if (erase_partial(areas[i].area, 0, &erased) != 0) {
            mpu_restore(mode);
            return 0;
        }
        progress += erased;
    }
    mpu_restore(mode);
    if (progress_cb)
        progress_cb(progress, total);
    return 1;
}

int erase_storage(progress_t cb)
{
    static const ref_t areas[] = {{&A1, 1}, {&A2, 1}};
    return erase_areas(areas, ARRAY_LENGTH(areas), cb);
}

int erase_device(progress_t cb)
{
    static const ref_t areas[] = {{&A1, 1}, {&A2, 1}, {&A3, 2}, {&A4, 3}};
#if MUTANT == 1
    return erase_areas(areas, ARRAY_LENGTH(areas) - 1, cb);
#else
    return erase_areas(areas, ARRAY_LENGTH(areas), cb);
#endif
}
