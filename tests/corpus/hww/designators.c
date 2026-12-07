/* Designators that reach inside a member (issue #93): a bit-field through its structure, as
 * Trezor's `ble_send_advertising_on` writes it, and the initializers after such a designation,
 * which continue in the sub-object it reaches into (C11 6.7.9p17: `{ .s.b = v, 6 }` is `s.b = v,
 * s.c = 6`).  A brace-enclosed initializer of a member initializes all of it, whatever came
 * before (`{ .s = {1, 2, 3}, .s = {v} }` leaves 0 in `s.b` and `s.c`).  Each mutant reads one
 * initializer the wrong way and changes one function. */
#include <stdint.h>
typedef struct {
  uint8_t a : 1;
  uint8_t b : 1;
  uint8_t rest : 6;
} flags_t;
typedef struct {
  uint8_t id;
  flags_t flags;
  uint8_t color;
} msg_t;
void send(const msg_t *m);

void advertise(int x, int y) {
#if MUTANT == 1
  msg_t m = {.id = 3, .flags.a = y ? 1 : 0, .flags.b = x ? 1 : 0, .flags.rest = 0, .color = 7};
#else
  msg_t m = {.id = 3, .flags.a = x ? 1 : 0, .flags.b = y ? 1 : 0, .flags.rest = 0, .color = 7};
#endif
  send(&m);
}

struct in {
  int a, b, c;
};
struct out {
  int x;
  struct in s;
  int y;
  struct in arr[2];
  int z;
};
union u {
  int i;
  struct in s;
};
struct w {
  union u u;
  int k;
};
void use(const void *p);

void cont(int v) {
#if MUTANT == 2
  struct out o = {.s.b = v, .y = 6, 7, 8}; /* the next initializer taken for the next member */
#else
  struct out o = {.s.b = v, 6, 7, 8};
#endif
  use(&o);
}

void elements(int v) {
#if MUTANT == 3
  struct out p = {.arr[1].a = v, .z = 2};
#else
  struct out p = {.arr[1].a = v, 2, 3, 4};
#endif
  use(&p);
}

void override(int v) {
  struct out q = {.s = {1, 2, 3}, .s.b = v};
  use(&q);
}

void back(int v) {
  struct out r = {.s.c = 1, 2, .x = v, 4, 5};
  use(&r);
}

void matrix(int v) {
  int m[2][3] = {[0][1] = v, 2, 3, 4};
  use(m);
}

void in_union(int v) {
#if MUTANT == 4
  struct w ww = {.u.s.b = v, .k = 2};
#else
  struct w ww = {.u.s.b = v, 2, 3};
#endif
  use(&ww);
}

void rebrace(int v) {
#if MUTANT == 5
  struct out o = {.s = {v, 2, 3}}; /* the earlier list's values kept */
#else
  struct out o = {.s = {1, 2, 3}, .s = {v}};
#endif
  use(&o);
}

void elided_again(int v) {
  struct out q = {.s = {1, 2, 3}, .x = 0, v};
  use(&q);
}

#if MUTANT == 6
static const struct out g1 = {.s.b = 5, .y = 6, 7, 8, .arr[1].c = 9};
#else
static const struct out g1 = {.s.b = 5, 6, 7, 8, .arr[1].c = 9};
#endif
static const msg_t g2 = {.flags.b = 1, .flags.rest = 5, .color = 2};
const void *tables(int i) { return i ? (const void *)&g1 : (const void *)&g2; }
