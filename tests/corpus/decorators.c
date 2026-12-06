/* MicroPython's compile_decorated: a loop over the decorators that counts the built-in ones,
   then a loop up to a bound computed from two variables (`i < n - builtins`), which the binary
   tests by `!=` at its head.  Each MUTANT changes the function. */
#include <stddef.h>

typedef struct {
    void *emit;
    unsigned opts;
} comp_t;

size_t extract_list(void *node, int kind, void ***items);
int is_builtin(comp_t *comp, size_t len, void **names);
void compile_node(comp_t *comp, void *node);
void emit_attr(void *emit, unsigned name);
unsigned compile_body(comp_t *comp, void *body);
void emit_call(void *emit, int args);
void store_id(comp_t *comp, unsigned name);

void decorated(comp_t *comp, void **nodes, size_t n, void *body) {
    size_t builtins = 0;
    for (size_t i = 0; i < n; i++) {
        void **names;
        size_t len = extract_list(nodes[i], 102, &names);
        if (is_builtin(comp, len, names)) {
#if MUTANT == 1
            builtins += 2;
#else
            builtins += 1;
#endif
        } else {
            compile_node(comp, names[0]);
            for (size_t j = 1; j < len; j++) {
                emit_attr(comp->emit, (unsigned)(size_t)names[j] >> 4);
            }
        }
    }
    unsigned name = compile_body(comp, body);
#if MUTANT == 2
    for (size_t i = 0; i <= n - builtins; i++) {
#elif MUTANT == 3
    for (size_t i = 1; i < n - builtins; i++) {
#elif MUTANT == 4
    for (size_t i = 0; i < n + builtins; i++) {
#elif MUTANT == 5
    for (size_t i = 0; i < n - builtins + (builtins == 40); i++) {
#else
    for (size_t i = 0; i < n - builtins; i++) {
#endif
#if MUTANT == 6
        emit_call(comp->emit, i == 50 ? 2 : 1);
#else
        emit_call(comp->emit, 1);
#endif
    }
    store_id(comp, name);
}
