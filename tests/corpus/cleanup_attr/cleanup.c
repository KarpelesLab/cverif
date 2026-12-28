/* GNU C's `cleanup` attribute (issue #263): when the variable goes out of scope, the function
 * is called with a pointer to it, on every way out of the scope.
 *
 * MUTANT builds the binary from a source that does by hand something else than the
 * attribute does (see each one): checked against this source without MUTANT, the function
 * it changes is a difference. */
#include <stddef.h>
#include <stdint.h>

/* Not defined here: the compiler cannot remove the calls. */
void wipe(void *p, size_t n);
void fill(uint8_t *p, int kind);
int take(void);
void give(void);
int op(int);
void note(int);
void first(int *);
void second(int *);

/* A buffer of secrets zeroed on every way out of the function, as BitBox02's
 * UTIL_CLEANUP_32 does: the variable with the attribute is a pointer to the buffer. */
static inline void zero32(uint8_t **p) { wipe(*p, 32); }
#define CLEANUP_32(var) uint8_t *var##_clean __attribute__((__cleanup__(zero32))) = var

int secret(uint8_t *out, int kind) {
  uint8_t buf[32];
#if MUTANT == 1
  /* By hand, and not on the first way out. */
  if (kind < 0) {
    return -1;
  }
  fill(buf, kind);
  if (buf[0] == 0) {
    wipe(buf, 32);
    return -2;
  }
  out[0] = buf[1];
  wipe(buf, 32);
  return 0;
#else
  CLEANUP_32(buf);
  if (kind < 0) {
    return -1;
  }
  fill(buf, kind);
  if (buf[0] == 0) {
    return -2;
  }
  out[0] = buf[1];
  return 0;
#endif
}

/* A lock given back on every way out, once it was taken. */
typedef struct {
  int held;
} lock_t;
static void release(lock_t *l) {
  if (l->held) {
    give();
  }
}

int locked(int x) {
  lock_t l __attribute__((cleanup(release))) = {take()};
  if (!l.held) {
    return -1;
  }
  if (x < 0) {
    return -2;
  }
  return op(x);
}

/* Two variables: the one declared last is cleaned first. */
int two(int a, int b) {
#if MUTANT == 2
  /* In the order of the declarations. */
  int x = a;
  int y = b;
  int r = op(x + y);
  first(&x);
  second(&y);
  return r;
#else
  int x __attribute__((cleanup(first))) = a;
  int y __attribute__((cleanup(second))) = b;
  return op(x + y);
#endif
}

/* The value returned is the one the variable has before its cleanup changes it. */
static void bump(int *p) {
  *p += 1;
  note(*p);
}

int value(int a) {
#if MUTANT == 3
  /* The cleanup before the value is taken. */
  int x = a;
  bump(&x);
  return x;
#else
  int x __attribute__((cleanup(bump))) = a;
  return x;
#endif
}

/* A structure whose members are returned: read before the cleanup clears them. */
struct pair {
  int a, b;
};
static void clear_pair(struct pair *p) {
  p->a = 0;
  p->b = 0;
  note(3);
}

int whole(int a, int b) {
  struct pair p __attribute__((cleanup(clear_pair))) = {a, b};
  p.a ^= b;
  return p.a | p.b;
}

/* Every spelling, before and after the declarator; one attribute before several
 * declarators is of each. */
int spellings(int a) {
  __attribute__((cleanup(first))) int u = a;
  int __attribute__((__cleanup__(second))) v = a + 1;
  int w __attribute__((cleanup(first))) = a + 2;
  [[gnu::cleanup(second)]] int x = a + 3;
  int y [[gnu::__cleanup__(first)]] = a + 4;
  __attribute__((cleanup(second))) int s = a + 5, t = a + 6;
  return op(u + v + w + x + y + s + t);
}

/* The body of a loop: cleaned at the end of each round, and where a round is left. */
int rounds(int n) {
  int sum = 0;
  for (int i = 0; i < n; i++) {
    int t __attribute__((cleanup(first))) = i;
    if (i == 1) {
      continue;
    }
    if (i == 2) {
      break;
    }
    sum += op(t);
  }
  return sum;
}

/* A variable of a `for` statement: cleaned once, when the loop ends. */
int header(int n) {
  int sum = 0;
  for (int i __attribute__((cleanup(first))) = 0; i < n; i++) {
    if (i == 2) {
      break;
    }
    sum += op(i);
  }
  note(sum);
  return sum;
}

/* A jump out of the scope, and one back before the declaration. */
int jumps(int a) {
  int tries = 0;
again:;
  {
    int t __attribute__((cleanup(first))) = a | tries;
    if (t < 0) {
      goto out;
    }
    if (tries == 0 && op(t)) {
      tries = 1;
      goto again;
    }
    note(t);
  }
out:
  return tries;
}

/* A block inside a `switch`. */
int cases(int k) {
  int r = 0;
  switch (k) {
  case 1: {
    int t __attribute__((cleanup(second))) = k;
    if (op(t)) {
      break;
    }
    r = 1;
  }
    r += 2;
    break;
  default:
    r = 9;
  }
  return r;
}

/* A statement expression: its value is taken before the cleanup. */
int inner(int a) {
  int r = ({
    int t __attribute__((cleanup(bump))) = a;
    t * 2;
  });
  return r + 1;
}

/* A variable that is not initialised is cleaned too. */
static void done(int *p) {
  (void)p;
  note(7);
}

int plain(int a) {
  int t __attribute__((cleanup(done)));
  if (a) {
    return 1;
  }
  return op(2);
}

/* A function returning nothing, left by falling off its end and by `return`. */
void nothing(int a) {
  int t __attribute__((cleanup(first))) = a;
  if (a < 0) {
    return;
  }
  note(t);
}

/* A `return` out of a statement expression inside the scope. */
int leaves(int a) {
  int x __attribute__((cleanup(first))) = a;
  int r = ({
    if (op(a)) {
      return 7;
    }
    a | 1;
  });
  note(r);
  return r;
}

/* A `break` out of a statement expression that declares the variable. */
int breaks(int a) {
  for (;;) {
    int r = ({
      int t __attribute__((cleanup(second))) = a;
      if (op(t)) {
        break;
      }
      t;
    });
    note(r);
    return r;
  }
  return -1;
}
