/* Calls into the non-secure state through cmse_nonsecure_call pointers (Trezor's secure
 * monitor, storage_callback_wrapper): GCC makes them through libgcc's
 * __gnu_cmse_nonsecure_call, with the target in r4.  Built with -mcmse. */
#ifdef PLAIN
#define NS
#else
#define NS __attribute__((cmse_nonsecure_call))
#endif
typedef int NS ns_fn_t(int);

int call_ns(ns_fn_t *f, int x) { return f(x + 1) * 2; }

void call_ns_void(void (*NS g)(void)) { g(); }

int twice(ns_fn_t *f, int a) { return f(1) + f(a); }

int live(ns_fn_t *f, int a, int b, int c, int d) {
  int x = a * 3, y = b * 5, z = c * 7, w = d * 11, v = a ^ b, u = c ^ d, t = a + d;
  int r = f(x);
  return r + x + y + z + w + v + u + t;
}

/* The attribute among the declaration specifiers of a pointer applies to nothing (GCC
 * warns and ignores it): an ordinary call through a pointer. */
long long ignored(long long NS (*g)(long long, int), long long a) { return g(a, 3) + 1; }

/* Floating point, and a 64-bit argument. */
typedef float NS nsf_t(float, int);
float callf(nsf_t *f, float a, int b) { return f(a * 2.0f, b) + 1.0f; }
long long calll(long long (*NS g)(long long, int), long long a) { return g(a, 3) + 1; }
