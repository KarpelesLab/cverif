/* A handler that looks its coin up in a table the program defines (not const, with an
   initialiser) through a static inline helper the binary inlines; the helper's loop
   returns early on error.  Many paths follow the lookup.  MUTANT (binary only) makes the
   binary differ from this source. */
#include <stdint.h>
#include <stdbool.h>

#ifndef MUTANT
#define MUTANT 0
#endif

typedef struct { uint32_t id; const char *name; uint8_t decimals; bool enabled; uint32_t fee; } coin_t;
coin_t coins[8] = {
  {1, "C0", 8, false, 1000}, {4, "C1", 8, true, 2000}, {7, "C2", 8, true, 3000},
  {10, "C3", 8, true, 4000}, {13, "C4", 8, false, 5000}, {16, "C5", 8, true, 6000},
  {19, "C6", 8, true, 7000}, {22, "C7", 8, true, 8000},
};
typedef struct { uint32_t coin; uint32_t amount; uint32_t flags; uint8_t n_out; } msg_t;

extern void send_failure(int code, const char *text);
extern void send_success(const char *text);
extern int confirm(int kind, const char *a, uint32_t b);
extern void layout_home(void);
extern int sign(const coin_t *c, const msg_t *m, uint8_t *out);
extern uint32_t fee_for(const coin_t *c, uint32_t n);

static inline const coin_t *coin_by_id(uint32_t id) {
    for (int i = 0; i < 8; i++) {
        if (coins[i].id == id) {
#if MUTANT == 1
            if (coins[i].enabled) { send_failure(3, "Coin disabled"); return 0; }
#else
            if (!coins[i].enabled) { send_failure(3, "Coin disabled"); return 0; }
#endif
            return &coins[i];
        }
    }
    send_failure(4, "Unknown coin");
    return 0;
}

void handle_sign(const msg_t *m, uint8_t *out) {
    const coin_t *c = coin_by_id(m->coin);
    if (!c) return;
    if (m->amount == 0) { send_failure(1, "Zero amount"); layout_home(); return; }
    uint32_t fee = fee_for(c, m->n_out);
#if MUTANT == 2
    if (fee > c->fee * 9) {
#else
    if (fee > c->fee * 10) {
#endif
        if (!confirm(100, c->name, fee)) { send_failure(2, "Cancelled"); layout_home(); return; }
    }
    if (m->flags & 1) { if (!confirm(0, c->name, m->amount)) { send_failure(2, "Cancelled"); layout_home(); return; } }
    if (m->flags & 2) { if (!confirm(1, c->name, m->amount + 1)) { send_failure(2, "Cancelled"); layout_home(); return; } }
    if (m->flags & 4) { if (!confirm(2, c->name, m->amount + 2)) { send_failure(2, "Cancelled"); layout_home(); return; } }
    if (m->flags & 8) { if (!confirm(3, c->name, m->amount + 3)) { send_failure(2, "Cancelled"); layout_home(); return; } }
    if (m->flags & 16) { if (!confirm(4, c->name, m->amount + 4)) { send_failure(2, "Cancelled"); layout_home(); return; } }
    if (m->flags & 32) { if (!confirm(5, c->name, m->amount + 5)) { send_failure(2, "Cancelled"); layout_home(); return; } }
    if (m->flags & 64) { if (!confirm(6, c->name, m->amount + 6)) { send_failure(2, "Cancelled"); layout_home(); return; } }
    if (m->flags & 128) { if (!confirm(7, c->name, m->amount + 7)) { send_failure(2, "Cancelled"); layout_home(); return; } }
    if (sign(c, m, out) != 0) { send_failure(9, "Signing failed"); layout_home(); return; }
    send_success("Signed");
    layout_home();
}
