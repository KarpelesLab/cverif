/* A query of a built-in cverif's tables do not know: the unit is not read. */
int f(int x) {
#if __has_builtin(__builtin_not_in_any_table)
  return x;
#else
  return -x;
#endif
}
