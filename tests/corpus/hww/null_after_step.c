/* Issue #85: a pointer formed by a step forward of a constant from another (`buf + 36`,
   `&p->m`) is not null, nor at or below the pointer it was formed from: pointer arithmetic
   stays within an object (C11 6.5.6p8), none wraps around the end of the address space, and
   a null pointer points to no object.  GCC deletes such tests (MicroPython's
   `mp_obj_new_exception_msg`: `o_str = (mp_obj_str_t *)(emg_buf + 36); if (o_str == NULL)`).

   Mutants: the test dropped where the pointer may be null or below its base: 1 a plain
   pointer read from memory, 2 a step of 0, 3 a step of a count that may be 0, 4 an integer
   sum (not pointer arithmetic), 5 a pointer formed on one arm of a branch only.  A step back
   (`buf - 8`) points into the object, so is not null either, and `buf + n` is null exactly
   when `buf` is (clang tests `buf == NULL`). */
typedef unsigned int uintptr_t;
#define NULL ((void *)0)
struct str {
  unsigned len;
  const char *data;
};
char *emg_buf;
struct str *no_str(void);
unsigned slen(const char *s);

struct str *new_msg(const char *msg) {
  struct str *o = (struct str *)(emg_buf + 36);
  if (o == NULL) {
    return no_str();
  }
  o->len = slen(msg);
  o->data = msg;
  return o;
}

/* The same as a truth value. */
struct str *new_msg_not(const char *msg) {
  struct str *o = (struct str *)(emg_buf + 8);
  if (!o) {
    return no_str();
  }
  o->len = slen(msg);
  return o;
}

/* The address of a member past the first. */
const char **member_addr(struct str **pp) {
  const char **d = &(*pp)->data;
  if (d == NULL) {
    return (const char **)no_str();
  }
  return d;
}

/* Compared with the pointer it was formed from. */
int above_base(char **pp) {
  char *p = *pp;
  char *q = p + 4;
  if (q <= p) {
    return slen(p);
  }
  return 7;
}

struct str *plain(const char *msg) {
  struct str *o = (struct str *)emg_buf;
#if MUTANT != 1
  if (o == NULL) {
    return no_str();
  }
#endif
  o->len = slen(msg);
  return o;
}

struct str *step_zero(const char *msg) {
  struct str *o = (struct str *)(emg_buf + 0);
#if MUTANT != 2
  if (o == NULL) {
    return no_str();
  }
#endif
  o->len = slen(msg);
  return o;
}

/* A step back: the result points into the object (not one past its end), so is not null. */
struct str *step_back(const char *msg) {
  struct str *o = (struct str *)(emg_buf - 8);
  if (o == NULL) {
    return no_str();
  }
  o->len = slen(msg);
  return o;
}

/* A variable step from the address of a member, as in #223. */
int member_step(struct str *p, unsigned n) {
  const char *data = (const char *)&p->data;
  return &data[n] == NULL;
}

struct str *var_step(const char *msg, unsigned n) {
  struct str *o = (struct str *)(emg_buf + n);
#if MUTANT != 3
  if (o == NULL) {
    return no_str();
  }
#endif
  o->len = slen(msg);
  return o;
}

struct str *int_sum(const char *msg) {
  struct str *o = (struct str *)((uintptr_t)emg_buf + 36);
#if MUTANT != 4
  if (o == NULL) {
    return no_str();
  }
#endif
  o->len = slen(msg);
  return o;
}

struct str *one_arm(const char *msg, int c) {
  char *b = emg_buf;
  struct str *o;
  if (c) {
    o = (struct str *)(b + 36);
    o->len = 1;
  } else {
    o = (struct str *)b;
  }
#if MUTANT != 5
  if (o == NULL) {
    return no_str();
  }
#endif
  o->len = slen(msg);
  return o;
}
