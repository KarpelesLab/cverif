/* Updating a table from the keyword arguments of a call (modelled on MicroPython's
 * `dict_update`): `lookup(...)->value = kwargs->table[i].value`.  The compilers read
 * `kwargs->table` before the call, to keep it in a register across it, and the value after
 * the call: an order C allows, as the call is indeterminately sequenced with each
 * evaluation of the caller that is not otherwise sequenced with it.  The call may change
 * `kwargs->table` for all anyone knows, so no other order explains the binary. */
typedef unsigned int size_t;
typedef struct {
    void *key, *value;
} elem_t;
typedef struct {
    size_t used, alloc;
    elem_t *table;
} map_t;

extern elem_t *lookup(map_t *map, void *key, int kind);

#ifndef MUTANT
#define MUTANT 0
#endif

void kw_update(map_t *self, map_t *kwargs) {
#if MUTANT == 4
    elem_t *t = kwargs->table;
#endif
    for (size_t i = 0; i < kwargs->alloc; i++) {
#if MUTANT == 4
        if ((size_t)t[i].key > 4) {
            lookup(self, t[i].key, 1)->value = t[i].value;
        }
#else
        if ((size_t)kwargs->table[i].key > 4) {
#if MUTANT == 1
            lookup(self, kwargs->table[i].key, 1)->value = kwargs->table[i].key;
#elif MUTANT == 2
            lookup(self, kwargs->table[i].key, 1)->key = kwargs->table[i].value;
#elif MUTANT == 3
            lookup(self, kwargs->table[i].key, 0)->value = kwargs->table[i].value;
#else
            lookup(self, kwargs->table[i].key, 1)->value = kwargs->table[i].value;
#endif
        }
#endif
    }
}

/* The same without a loop, the table found through two pointers. */
void set_first(map_t *self, map_t **from) {
#if MUTANT == 5
    elem_t *t = (*from)->table;
    void *v = t->value;
    lookup(self, (*from)->table->key, 1)->value = v == 0 ? t->key : v;
#else
    lookup(self, (*from)->table->key, 1)->value = (*from)->table->value;
#endif
}
