/* The prelude an emitter writes before a function's code (modelled on MicroPython's
 * mp_emit_bc_start_pass): bytes stored through a pointer into a buffer the emitter holds,
 * which C lets point anywhere, the emitter itself included, so that the code reads the
 * emitter's pass and offset again after each byte.  -DMUTANT=n changes the code: a marker
 * bit of 0x40 instead of 0x80 (1), a count shifted by one bit instead of two (2), another
 * by two instead of one (3), the last byte written only in one pass (4). */
#include <stddef.h>
#include <stdint.h>

typedef unsigned char byte;

typedef struct {
    byte pass;
    byte suppress;
    uint16_t pad;
    size_t offset;
    size_t size;
    byte *base;
    byte dummy[4];
} emit_t;

typedef struct {
    uint16_t flags;
    uint16_t num_pos;
    uint16_t num_kw;
    uint16_t num_def;
    uint16_t locals;
    uint16_t stack;
    uint16_t exc;
} scope_t;

#ifndef MUTANT
#define MUTANT 0
#endif

static byte *cur(emit_t *emit, size_t n) {
    if (emit->pass < 3) {
        emit->offset += n;
        return emit->dummy;
    }
    byte *c = emit->base + emit->offset;
    emit->offset += n;
    return c;
}

static void put(emit_t *emit, byte b) {
    *cur(emit, 1) = b;
}

void start(emit_t *emit, int pass, scope_t *scope) {
    emit->pass = pass;
    emit->suppress = 0;
    emit->offset = 0;
    size_t S = scope->locals + scope->stack;
    if (S == 0) {
        S = 1;
    }
    size_t E = scope->exc;
    size_t F = scope->flags & 0xf;
    size_t A = scope->num_pos;
    size_t K = scope->num_kw;
    size_t D = scope->num_def;
    S -= 1;
    uint8_t z = (S & 0xf) << 3 | (E & 1) << 2 | (A & 3);
    S >>= 4;
    E >>= 1;
    A >>= 2;
    while (S | E | F | A | K | D) {
#if MUTANT == 1
        put(emit, 0x40 | z);
#else
        put(emit, 0x80 | z);
#endif
        z = (F & 1) << 6 | (S & 3) << 4 | (K & 1) << 3 | (A & 1) << 2 | (E & 1) << 1 | (D & 1);
#if MUTANT == 2
        S >>= 1;
#else
        S >>= 2;
#endif
        E >>= 1;
        F >>= 1;
        A >>= 1;
        K >>= 1;
#if MUTANT == 3
        D >>= 2;
#else
        D >>= 1;
#endif
    }
#if MUTANT == 4
    if (emit->pass != 4)
#endif
    put(emit, z);
    emit->size = emit->offset;
}
