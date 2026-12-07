/* GNU attributes (`__attribute__((...))`).  `packed` on one member packs that member (GCC and
 * clang give it an alignment of one byte, one bit for a bit-field), wherever it is written
 * in the member's declaration.  `used` says code the source does not show may call the
 * function: its callers are not only those of the source, and it is verified for every
 * argument.  The attributes that only ask for diagnostics, choose how code is placed or
 * optimised, or let the compiler assume something are read and dropped.  Each mutant
 * builds the binary without one attribute, which the source still has. */
#if MUTANT == 1
#define MPACK
#else
#define MPACK __attribute__((packed))
#endif
#if MUTANT == 2
#define USED
#else
#define USED __attribute__((used))
#endif

struct mp {
  char c;
  int x MPACK;
};
int member_packed(struct mp *p) { return p->x + (int)sizeof(struct mp); }

struct mp2 {
  char c;
  MPACK int x;
  short y;
};
int member_packed_spec(struct mp2 *p) { return p->x + p->y + (int)sizeof(struct mp2); }

struct mbf {
  char c;
  unsigned v : 12 MPACK;
  unsigned w : 30 MPACK;
};
int member_bitfield(struct mbf *p) { return p->v + p->w + (int)sizeof(struct mbf); }

static USED __attribute__((noinline)) int helper(int x) { return x & 2 ? 10 : 20; }
int call_helper(void) { return helper(1) + helper(5); }

/* Attributes that change nothing the program does. */
extern int ext(int) __attribute__((pure, warn_unused_result, leaf, nothrow));
extern int cst(int) __attribute__((__const__, __cold__));
void *get(unsigned) __attribute__((malloc, alloc_size(1), returns_nonnull, assume_aligned(4)));
int fmt(const char *, ...) __attribute__((format(printf, 1, 2), access(read_only, 1), nonnull(1)));
__attribute__((section(".text.hint"), noinline, hot, optimize("Os"), no_instrument_function, visibility("default")))
int hints(int a, int b) {
  __attribute__((unused)) int t = a;
  return ext(a) + cst(b) + fmt("%d", t) + (int)get(4);
}
