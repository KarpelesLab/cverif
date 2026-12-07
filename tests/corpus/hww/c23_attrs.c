/* C23 attribute specifier sequences (issue #94): `[[fallthrough]];` as Trezor's
 * `jpegdec_process` writes it, and the standard, `gnu::` and `clang::` attributes that change
 * nothing the program does, on declarations, members, enumerators, parameters, declarators
 * and statements.  `[[gnu::packed]]` means what `__attribute__((packed))` does.  GCC and clang
 * accept them in -std=gnu11 as in -std=c23.  Each mutant changes one function. */
int g(int);
[[noreturn]] void die(void);
[[nodiscard]] int h(int);
[[deprecated("use h")]] int old(int);
struct [[deprecated]] pt {
  int x [[maybe_unused]];
  [[maybe_unused]] int y;
};
enum [[deprecated]] e { E1 [[deprecated]] = 1, E2 };
[[gnu::always_inline]] static inline int sq(int x) { return x * x; }

int dispatch(int s) {
  switch (s) {
  case 1:
    if (g(s))
      return 0;
#if MUTANT == 1
    break; /* no fall through */
#else
    [[fallthrough]];
#endif
  case 2:
    return g(2);
  case 3:
    g(3);
    [[__fallthrough__]];
  default:
    break;
  }
  return -1;
}

int decls([[maybe_unused]] int a, int b [[maybe_unused]]) {
  [[maybe_unused]] int t = sq(b);
  int arr [[maybe_unused]][2] = {1, 2};
  [[gnu::unused]] struct pt p = {1, 2};
  if (b < 0) {
    [[maybe_unused]] int q = 1;
  }
  if (a == 7)
    die();
#if MUTANT == 2
  return t + arr[0] + p.y + E2;
#else
  return t + arr[1] + p.y + E2;
#endif
}

#if MUTANT == 3
struct pk { char c; int i; };
#else
struct [[gnu::packed]] pk { char c; int i; };
#endif
int packed_size(struct pk *p) { return sizeof(struct pk) + p->i; }
