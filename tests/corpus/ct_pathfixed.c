/* #112: a register computed from a secret that the path condition fixes to a constant is
 * public on that path.  `f` is hand-written (`ct_pathfixed.s`, built with -DNO_F) as GCC
 * compiled it in firmware: `result`, 0 on the path that calls `get`, is passed as `parity`
 * (`mov r1, r5`) for the NULL.  The branch on `result` (whether the key is valid) is a real
 * violation of `f`; `get` is called only where `r5 == 0`, in both runs.
 *
 * MUTANT 1: `f` calls `get` where `result != 0`, passing `result`: the path does not fix
 * it, so `get` is given a secret `parity` (a violation, and so `f` too).
 * `g`: the address of a load reveals `i` (a violation), then `i` is passed as `parity`: only
 * branch conditions are taken as the same in both runs past a violation, not every value
 * revealed so, so `get` is given a secret `parity`. */
#include <stddef.h>
#include <stdint.h>

__attribute__((noipa)) int valid(const unsigned char *k)
{
    unsigned x = 0;
    for (int i = 0; i < 4; i++)
        x |= k[i];
    return x != 0;
}

__attribute__((noipa)) int get(int *out, int *parity, const unsigned char *k)
{
    int t = k[0] & 1;
    if (parity != NULL)
        *parity = t;
    out[0] = 1;
    return 1;
}

#ifndef NO_F
#if MUTANT == 1
int f(const unsigned char *key, int *out)
{
    int result = valid(key) - 1;
    if (result != 0) {
        if (get(out, (int *)(intptr_t)result, key) != 1)
            result = -1;
        else
            result = 0;
    }
    return result;
}
#else
int f(const unsigned char *key, int *out)
{
    int result = 0;
    if (valid(key) != 1)
        result = -1;
    if (result == 0) {
        if (get(out, NULL, key) != 1)
            result = -1;
    }
    return result;
}
#endif
#endif

static const unsigned char tbl[256] = {1, 2, 3};

int g(const unsigned char *key, int *out)
{
    int i = key[0];
    out[1] = tbl[i];
    return get(out, (int *)(intptr_t)i, key);
}
