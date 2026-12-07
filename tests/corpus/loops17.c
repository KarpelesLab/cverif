/* Reading an array of words whose address a callee returned, while a word-sized local the
 * callee was handed the address of is visible to external code (modelled on MicroPython's
 * `compile_trailer_paren_helper`): `args[i]` may be the local itself.  The local is aligned
 * as its type requires, so a word read through `args` either is the local or misses it,
 * and the source's read is one word, as the binary's is.  A byte the program stores into
 * the local must still be seen by a read that lands there. */
typedef unsigned int size_t;
typedef unsigned int node_t;

extern size_t extract(node_t *pn, node_t **out);
extern void emit(node_t v);

#ifndef MUTANT
#define MUTANT 0
#endif

void walk(node_t pn) {
    node_t *args;
    size_t n = extract(&pn, &args);
    for (size_t i = 0; i < n; i++) {
#if MUTANT == 1
        emit(args[i] + 1);
#elif MUTANT == 2
        emit(args[n - 1 - i]);
#else
        emit(args[i]);
#endif
    }
}

/* A byte stored into the local between the call and the read: if `args` points at the
 * local, the read sees it. */
node_t poke(node_t pn) {
    node_t *args;
    size_t n = extract(&pn, &args);
    node_t v;
#if MUTANT == 3
    v = n ? args[0] : 0;
    ((unsigned char *)&pn)[1] = 7;
#else
    ((unsigned char *)&pn)[1] = 7;
    v = n ? args[0] : 0;
#endif
    return v + pn;
}

/* The same in a loop: each iteration stores one byte of the local, then reads a word. */
node_t poke_loop(node_t pn) {
    node_t *args;
    size_t n = extract(&pn, &args);
    node_t s = 0;
    for (size_t i = 0; i < n; i++) {
#if MUTANT == 4
        s += args[i];
        ((unsigned char *)&pn)[2] = (unsigned char)i;
#else
        ((unsigned char *)&pn)[2] = (unsigned char)i;
        s += args[i];
#endif
    }
    return s + pn;
}
