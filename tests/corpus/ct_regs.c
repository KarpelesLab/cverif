/* Registers that carry no parameter of a callee (#124).  After `mix`, given secrets, r1 and
 * the other caller-saved registers hold what it left: secret.  `is_retryable` takes one
 * parameter and `release` none: neither reads r1, and the call is constant time (the callee
 * is checked with every register that carries no parameter secret).  `ct_regs_mut.s` is an
 * `is_retryable` whose time depends on r1: a violation of the callee and of `top`. */
#include <stdint.h>

volatile uint32_t sink;
uintptr_t __stack_chk_guard = 0x5a5a1234;

void __stack_chk_fail(void) {
  for (;;) {
  }
}

__attribute__((noinline)) int mix(const uint8_t *k) {
  uint32_t a = 0;
  for (int i = 0; i < 4; i++) a ^= k[i];
  volatile uint32_t t = a; /* (in its own frame: nothing secret left in memory) */
  (void)t;
  return 5;
}

#ifndef NO_CALLEE
__attribute__((noinline)) int is_retryable(int ret) {
  return ret == 3 || ret == 7 || ret == 11;
}
#else
int is_retryable(int ret);
#endif

__attribute__((noinline)) void release(void) { sink = 1; }

int top(const uint8_t *key, int pub) {
  mix(key);
  int x = is_retryable(pub);
  sink = 7;
  release();
  sink = 8;
  return x;
}

void _start(void) {
  uint8_t k[4] = {0};
  top(k, 1);
  for (;;) {
  }
}
