/* GNU attributes that change what the program means and that the model does not represent:
 * each function is reported unsupported, not verified without them.  MUTANT builds the
 * binary without the attribute, as a model that ignored it would read the source: it must
 * not be proved either.  (`cleanup` is modelled, issue #263: its function is proved, and
 * the binary without the attribute is a difference.) */
#if MUTANT
#define ATTR(a)
#else
#define ATTR(a) __attribute__((a))
#endif
void rel(int *);
int g(int);

/* A 64-bit int. */
long long mode_di(int a) {
  int x ATTR(mode(DI)) = a;
  x <<= 8;
  return x;
}

/* rel(&x) is called when x goes out of scope. */
int cleanup_call(int s) {
  int x ATTR(cleanup(rel)) = s;
  return x + 1;
}

/* An attribute nobody knows. */
int unknown(int s) {
  int x __attribute__((frobnicate)) = g(s);
  return x;
}
