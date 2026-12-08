/* A query: not_sure, the unit is read under both answers. */
int f(int x) {
#if __has_builtin(__builtin_not_in_any_table)
  return x;
#else
  return -x;
#endif
}
