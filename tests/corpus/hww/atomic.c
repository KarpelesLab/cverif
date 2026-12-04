/* GCC's __atomic and __sync built-ins and C11's <stdatomic.h>, as trezor-crypto's
   zkp_context.c uses them: expanded inline (dmb, ldrex/strex loops, plain loads and
   stores) or calls of the atomic library on cores without exclusive accesses.
   Built with -DMUTANT=n, function n's order is weaker than the source's. */
#include <stdatomic.h>
#include <stdbool.h>
#include <stddef.h>
#ifndef MUTANT
#define MUTANT 0
#endif
#define ORDER(n, mo) (MUTANT == (n) ? __ATOMIC_RELAXED : (mo))
void destroy_ctx(void *c);
void memzero(void *p, size_t n);
static unsigned char context_buffer[64];
void *context;
static volatile atomic_flag locked;

void zkp_context_destroy(void) {
  destroy_ctx(context);
  memzero(context_buffer, sizeof(context_buffer));
  atomic_flag_clear(&locked);
  context = NULL;
}

void *zkp_context_acquire_writable(void) {
  if (atomic_flag_test_and_set(&locked)) {
    return NULL;
  }
  return context;
}

void zkp_context_release_writable(void) { atomic_flag_clear(&locked); }

int x, data;
unsigned char b;
unsigned short h;
int *pp;
int ld(void) { return __atomic_load_n(&x, ORDER(1, __ATOMIC_SEQ_CST)); }
int lda(void) { return __atomic_load_n(&x, __ATOMIC_ACQUIRE); }
int ldr(void) { return __atomic_load_n(&x, __ATOMIC_RELAXED); }
void st(int v) { __atomic_store_n(&x, v, ORDER(2, __ATOMIC_SEQ_CST)); }
void str(int v) { __atomic_store_n(&x, v, __ATOMIC_RELEASE); }
void sth(unsigned short v) { __atomic_store_n(&h, v, __ATOMIC_RELAXED); }
int xch(int v) { return __atomic_exchange_n(&x, v, ORDER(3, __ATOMIC_SEQ_CST)); }
int fadd(int v) { return __atomic_fetch_add(&x, v, __ATOMIC_RELAXED); }
int addf(int v) { return __atomic_add_fetch(&x, v, ORDER(4, __ATOMIC_ACQ_REL)); }
int forr(int v) { return __atomic_fetch_or(&x, v, __ATOMIC_ACQUIRE); }
int fsub(int v) { return __atomic_fetch_sub(&x, v, __ATOMIC_RELEASE); }
bool cas(int *e, int d) {
  return __atomic_compare_exchange_n(&x, e, d, 0, ORDER(5, __ATOMIC_SEQ_CST), __ATOMIC_RELAXED);
}
bool casw(int *e, int d) { return __atomic_compare_exchange_n(&x, e, d, 1, __ATOMIC_ACQUIRE, __ATOMIC_RELAXED); }
int sfa(int v) { return __sync_fetch_and_add(&x, v); }
int sva(int o, int n) { return __sync_val_compare_and_swap(&x, o, n); }
int slts(void) { return __sync_lock_test_and_set(&b, 1); }
void slr(void) { __sync_lock_release(&b); }
int tas(void) { return __atomic_test_and_set(&b, __ATOMIC_SEQ_CST) ? 3 : 4; }
void clr(void) { __atomic_clear(&b, __ATOMIC_RELEASE); }
int *pfa(void) { return __atomic_fetch_add(&pp, 4, __ATOMIC_SEQ_CST); }
/* A plain store before a release store: published by it. */
void publish(int v) {
  data = v;
  __atomic_store_n(&x, 1, ORDER(6, __ATOMIC_RELEASE));
}
int c11(void) {
  static atomic_int n;
  atomic_fetch_add(&n, 2);
  return atomic_load_explicit(&n, memory_order_acquire);
}
