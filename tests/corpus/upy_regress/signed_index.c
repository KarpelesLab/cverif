typedef struct {
    unsigned count;
} Table;

#if MUTANT
#define VALUE(i) (7 + ((i) >= 0xfffffff8u))
#else
#define VALUE(i) 7
#endif

// out can point one past a 16-element array. The cast makes all
// indices negative. With count = 0xfffffff9, the ninth write differs.
void field_count(const Table *t, unsigned short *out) {
    for (unsigned i = 0xfffffff0u; i < t->count; ++i) {
        out[(int)i] = VALUE(i);
    }
}

void local_count(unsigned count, unsigned short *out) {
    for (unsigned i = 0xfffffff0u; i < count; ++i) {
        out[(int)i] = VALUE(i);
    }
}
