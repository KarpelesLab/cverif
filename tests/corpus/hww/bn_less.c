/* bn_is_less of trezor-crypto's bignum.c (Trezor One builds it at -O3): one comparison as a
 * value per limb, which GCC computes with predicated moves (an IT block each).
 * MUTANT=n builds a wrong version for the tests. */
typedef unsigned int uint32_t;
#define BN_LIMBS 9
typedef struct {
    uint32_t val[BN_LIMBS];
} bignum256;

int bn_is_less(const bignum256 *x, const bignum256 *y) {
    uint32_t res1 = 0;
    uint32_t res2 = 0;
    for (int i = BN_LIMBS - 1; i >= 0; i--) {
#if MUTANT == 1
        res1 = (res1 << 1) | (x->val[i] <= y->val[i]);
#else
        res1 = (res1 << 1) | (x->val[i] < y->val[i]);
#endif
        res2 = (res2 << 1) | (x->val[i] > y->val[i]);
    }
#if MUTANT == 2
    return res1 >= res2;
#else
    return res1 > res2;
#endif
}
