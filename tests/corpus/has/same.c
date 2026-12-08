/* A built-in no table has, whose branches mean the same: proved under both readings. */
unsigned g(unsigned a) { return a * 3; }
unsigned f(unsigned a, unsigned b) {
#if __has_builtin(__builtin_not_in_any_table)
  return a + b;
#else
  return b + a;
#endif
}
unsigned h(unsigned a, unsigned b) { return f(a, b) ^ 1; }
