/* Callers of a static inline helper whose loop over a table the program defines (not const,
   with an initialiser) returns early on error; `loop0` calls it in a loop of its own.  MUTANT
   (binary only) makes `loop0` differ from this source.  (Generated: the other callers only
   give the binary the layout in which the issue showed.) */
#include <stdint.h>
#define N 7
#ifndef MUTANT
#define MUTANT 0
#endif
struct ent { uint32_t id; uint8_t on; uint8_t w; };
struct ent tab[N] = { {2, 0, 1}, {7, 1, 2}, {12, 1, 3}, {17, 0, 4}, {22, 1, 5}, {27, 1, 6}, {32, 0, 7} };
struct msg { uint32_t a, b, c, f; };
extern void fail(int);
extern int g(int, int);
extern int ask(int, uint32_t);
static inline int helper(uint32_t id) {
    int s = 0;
    for (int i = 0; i < N; i++) {
        if (tab[i].id == id && !tab[i].on) { fail(5); return -1; }
        s += tab[i].w;
    }
    return s & 0xff;
}
int straight0(const struct msg *m, uint8_t *out) {
    int i = helper(m->a);
    if (i < 0) return i;
    
    out[0] = i; return g(i, m->b);
}
int straight6(const struct msg *m, uint8_t *out) {
    int i = helper(m->a);
    if (i < 0) return i;
    if (m->f & 1) { if (!ask(0, m->c + 0)) { fail(10); return -9; } }
    if (m->f & 2) { if (!ask(1, m->c + 1)) { fail(11); return -9; } }
    if (m->f & 4) { if (!ask(2, m->c + 2)) { fail(12); return -9; } }
    if (m->f & 8) { if (!ask(3, m->c + 3)) { fail(13); return -9; } }
    if (m->f & 16) { if (!ask(4, m->c + 4)) { fail(14); return -9; } }
    if (m->f & 32) { if (!ask(5, m->c + 5)) { fail(15); return -9; } }
    out[0] = i; return g(i, m->b);
}
int loop0(const uint32_t *ids, int n) {
    int acc = 0;
    for (int k = 0; k < n; k++) {
        int i = helper(ids[k]);
        if (i < 0) { fail(k + (MUTANT == 2)); return i; }
        acc += i * 3 + k + (MUTANT == 1);
        if (acc > 1000) acc = g(acc, k);
    }
    return acc;
}
int twice0(const struct msg *m) {
    int i = helper(m->a);
    if (i < 0) return i;
    int j = helper(m->b);
    if (j < 0) { fail(j); return j; }
    
    return g(i, j);
}
int twice6(const struct msg *m) {
    int i = helper(m->a);
    if (i < 0) return i;
    int j = helper(m->b);
    if (j < 0) { fail(j); return j; }
    if (m->f & 1) { if (!ask(0, m->c + 0)) { fail(10); return -9; } }
    if (m->f & 2) { if (!ask(1, m->c + 1)) { fail(11); return -9; } }
    if (m->f & 4) { if (!ask(2, m->c + 2)) { fail(12); return -9; } }
    if (m->f & 8) { if (!ask(3, m->c + 3)) { fail(13); return -9; } }
    if (m->f & 16) { if (!ask(4, m->c + 4)) { fail(14); return -9; } }
    if (m->f & 32) { if (!ask(5, m->c + 5)) { fail(15); return -9; } }
    return g(i, j);
}
