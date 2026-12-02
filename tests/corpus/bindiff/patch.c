/* Corpus for binary-to-binary comparison (tests/bindiff.rs).
 *
 *   -DPATCH    a firmware patch: clampv() and the limit inlined into store_limited() change,
 *              added_fn() appears and removed_fn() goes away;
 *   -DREORDER  the same program with its data laid out differently.
 */

extern void ext_log(int);

#if REORDER
int g_pad[3] = {7, 8, 9};
int g_limit = 10;
int g_count;
#else
int g_count;
int g_limit = 10;
#endif

struct pair {
    int a, b;
};
struct pair g_pair = {1, 2};

const int k_table[4] = {1, 2, 3, 4};

/* Patched; every caller in the file calls it. */
__attribute__((noinline)) int clampv(int x) {
#if PATCH
    return x > 100 ? 100 : x;
#else
    return x > 99 ? 99 : x;
#endif
}

/* Calls the patched function: the same code, equivalent modulo clampv. */
void add_clamped(int x) { g_count += clampv(x); }

static inline __attribute__((always_inline)) int limited(int x) {
#if PATCH
    return x > 7 ? 7 : x;
#else
    return x > 8 ? 8 : x;
#endif
}

/* Inlines the patched limit: different. */
void store_limited(int x) { g_pair.b = limited(x); }

/* Untouched by the patch. */
int table_at(unsigned i) { return k_table[i & 3]; }
void bump(void) { g_count++; }
int *limit_addr(void) { return &g_limit; }
int pair_sum(void) { return g_pair.a + g_pair.b + g_limit; }
const char *name(void) { return "bindiff"; }
void log_count(void) { ext_log(g_count + 1); }

__attribute__((noinline)) int twice(int x) { return 2 * x; }
int (*const k_ops[2])(int) = {clampv, twice};
int via_table(unsigned i, int x) { return k_ops[i & 1](x); }
int (*op_addr(void))(int) { return twice; }

/* For the binary patch: 0x5a is an immediate of key(). */
__attribute__((noinline)) unsigned key(unsigned x) { return x ^ 0x5a; }
void use_key(unsigned x) { g_pair.a = (int)key(x); }

#if PATCH
int added_fn(int x) { return x + 1; }
#else
int removed_fn(int x) { return x - 1; }
#endif
