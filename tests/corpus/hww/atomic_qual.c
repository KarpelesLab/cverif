/* Objects of _Atomic type accessed as plain lvalues: each access is an atomic, sequentially
   consistent one (a compound assignment one atomic read-modify-write), which cverif does
   not model.  Built with -DPLAIN, the same code without _Atomic: plain accesses, no
   barriers, a torn read-modify-write, which must not be proved either. */
#include <stdatomic.h>
#ifdef PLAIN
#define AT
#else
#define AT _Atomic
#endif
AT int counter;
atomic_int ready;
int *AT ap;
struct one { int a; };
AT struct one box;
void st(int v) { counter = v; }
int ld(void) { return counter; }
void inc(void) { counter++; }
void add(int v) { counter += v; }
int peek(void) { return *ap; }
int whole(void) { struct one t = box; return t.a; }
int member(void) { return box.a; }
/* Through the atomic built-ins: modelled. */
int via_builtin(void) {
  atomic_fetch_add(&ready, 1);
  return atomic_load(&ready);
}
