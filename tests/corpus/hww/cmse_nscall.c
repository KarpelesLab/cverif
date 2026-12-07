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

/* The attribute in the declaration of a typedef of a pointer, an object or a type name
 * applies to the function type pointed to (#90: Trezor's storage_callback_wrapper). */
typedef int (*cb_t)(int);
typedef NS cb_t ns_cb_t;
typedef cb_t NS ns_cb2_t;
typedef NS int (*ns_ptr_t)(int);
static ns_cb_t cb;
void set_cb(cb_t f) { cb = (ns_cb_t)f; }
int wrapper(int a) {
  if (cb != 0) return cb(a);
  return 0;
}
int via_typedefs(cb_t f, ns_ptr_t g, int a) { return ((ns_cb2_t)f)(a) - g(a); }
int via_cast(cb_t f, int a) {
  NS cb_t h = (NS cb_t)f;
  return h(a) + 1;
}

/* In the declaration of a parameter or a member it applies to nothing (GCC warns and
 * ignores it). */
struct cbs { NS cb_t f; };
int ignored_param(NS cb_t f, int a) { return f(a) + 1; }
int ignored_member(struct cbs *s, int a) { return s->f(a) + 1; }
