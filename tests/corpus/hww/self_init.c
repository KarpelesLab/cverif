/* An object used in its own initializer (issue #89): in scope from the end of its declarator
 * (C11 6.2.1p7).  Each element assigned its own value inside the list, as Trezor's
 * `time_gmtime1970` (core/embed/upymod/modutime.c) builds its tuple, and the address of the
 * object itself, are the same whatever the order of the items; each mutant changes one
 * function. */
int g(int);
int use(const int *v, int n);
void *new_int(int);
void *new_tuple(int n, void *const *items);

int f(int x) {
#if MUTANT == 5
  /* the values in each other's elements, the calls in the same order */
  int a = g(x), b = g(x + 1);
  int t[2] = {t[0] = b, t[1] = a};
#else
  int t[2] = {
#if MUTANT == 1
      t[0] = g(x + 1), /* a wrong value stored */
#else
      t[0] = g(x),
#endif
      t[1] = g(x + 1),
  };
#endif
  return use(t, 2);
}

struct tm {
  int year, mon, mday, hour, min, sec, wday, yday;
};

void *gmtime_tuple(const struct tm *tm) {
  void *tuple[8] = {
      tuple[0] = new_int(tm->year),
      tuple[1] = new_int(tm->mon),
      tuple[2] = new_int(tm->mday),
      tuple[3] = new_int(tm->hour),
#if MUTANT == 2
      tuple[4] = new_int(tm->sec), /* the wrong field */
      tuple[5] = new_int(tm->min),
#else
      tuple[4] = new_int(tm->min),
      tuple[5] = new_int(tm->sec),
#endif
      tuple[6] = new_int(tm->wday),
      tuple[7] = new_int(tm->yday),
  };
  return new_tuple(8, tuple);
}

struct node {
  struct node *next, *prev;
  int v;
};
int walk(struct node *);

int ring(int v) {
#if MUTANT == 3
  struct node n = {&n, (struct node *)&n.v, v}; /* the wrong address */
#else
  struct node n = {&n, &n, v};
#endif
  return walk(&n);
}

int outer = 5;
int shadow(int x) {
  /* the inner `outer`, not the global */
  int outer = (outer = x * 2);
#if MUTANT == 4
  return outer + 1;
#else
  return outer;
#endif
}
