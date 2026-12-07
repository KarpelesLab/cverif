/* GNU statement expressions with control flow inside (issue #92): Trezor's
 * `TROPIC_RETRY_COMMAND` (a loop with `break` and `continue` around a command, the value of
 * the last command the value of the expression) and the other forms control flow takes inside
 * one: a selection, a `break` or `continue` of a loop outside the expression, a `return` and a
 * `goto` out of it, one of type void, and one in each kind of operand (after `&&`, `||`, in an
 * arm of `?:`, after a comma, in a condition, an initializer, a `while` condition, another
 * statement expression).  Each mutant changes one function. */
int cmd(void);
int g(int);
int restart(void);
void note(int);

#define FIRST(c)                                                                                                       \
  ({                                                                                                                   \
    int r_ = c;                                                                                                        \
    if (r_ < 0)                                                                                                        \
      r_ = 0;                                                                                                          \
    r_;                                                                                                                \
  })
#if MUTANT == 1
#define FIRST_M(c)                                                                                                     \
  ({                                                                                                                   \
    int r_ = c;                                                                                                        \
    if (r_ < 0)                                                                                                        \
      r_ = 1;                                                                                                          \
    r_;                                                                                                                \
  })
#else
#define FIRST_M FIRST
#endif

int first(void) { return FIRST_M(cmd()) + 1; }

#define MAX_RETRIES 3
#if MUTANT == 2
#define RETRIES (MAX_RETRIES - 2)
#else
#define RETRIES (MAX_RETRIES - 1)
#endif
#define RETRY(command)                                                                                                 \
  ({                                                                                                                   \
    int res = command;                                                                                                 \
    for (int i = 0; i < RETRIES; i++) {                                                                                \
      if (res != 5)                                                                                                    \
        break;                                                                                                         \
      if (!restart())                                                                                                  \
        break;                                                                                                         \
      if (i == 0) {                                                                                                    \
        note(i);                                                                                                       \
        continue;                                                                                                      \
      }                                                                                                                \
      res = command;                                                                                                   \
    }                                                                                                                  \
    res;                                                                                                               \
  })

int retry(int x) {
  int r = RETRY(g(x));
  if (r != 0)
    return -1;
  return RETRY(g(x + 1));
}

int retry_cond(int x) {
  if (RETRY(g(x)) != 0)
    return 1;
  return 0;
}

/* `break` and `continue` of the loop the expression is in. */
int outer_loop(int n) {
  int sum = 0;
  for (int i = 0; i < n; i++) {
    sum += ({
      int v = g(i);
#if MUTANT == 3
      if (v < 0)
        continue;
      if (v == 0)
        break;
#else
      if (v < 0)
        break;
      if (v == 0)
        continue;
#endif
      v;
    });
  }
  return sum;
}

/* `return` and `goto` out of the expression. */
int leave(int x) {
  int v = ({
    int t = g(x);
    if (t < 0)
      return t;
    if (t == 0)
      goto zero;
#if MUTANT == 5
    t * 3;
#else
    t * 2;
#endif
  });
  return v + 1;
zero:
  return 7;
}

/* Of type void, as a statement. */
void void_expr(int x) {
  ({
    if (x)
      note(1);
    else
      note(2);
  });
  note(3);
}

/* In each kind of operand. */
int operands(int x) {
#if MUTANT == 4
  int a = x > 0 || FIRST(g(x));
#else
  int a = x > 0 && FIRST(g(x));
#endif
  int b = x > 1 || FIRST(g(x + 1));
  int c = x > 2 ? FIRST(g(x + 2)) : 5;
  int d = (note(x), FIRST(g(x + 3)));
  return a + b + c + d;
}

int in_while(int x) {
  int n = 0;
  while (({
    int t = g(n);
    if (t > x)
      t = x;
    t;
  }) > 0)
    n++;
  return n;
}

int nested(int x) {
  return ({
    int s = 0;
#if MUTANT == 6
    for (int i = 0; i < 3; i++)
#else
    for (int i = 0; i < 2; i++)
#endif
      s += FIRST(g(x + i));
    s;
  });
}

/* Next to other operands with calls, evaluated before or after them (in C, in either order;
 * GCC and clang evaluate them from left to right), and of structure type. */
int h(int);
int use(int, int);
int args(int x) {
#if MUTANT == 7
  return use(h(x), FIRST(g(x + 1)));
#else
  return use(h(x), FIRST(g(x)));
#endif
}
int sum_after(int x) { return h(x) + FIRST(g(x)); }
int sum_before(int x) { return FIRST(g(x)) + h(x); }
struct pair {
  int a, b;
};
struct pair make(void);
int record(void) {
  struct pair v = ({
    struct pair t = make();
    if (t.a < 0)
      t.a = 0;
    t;
  });
  return v.a + v.b;
}
