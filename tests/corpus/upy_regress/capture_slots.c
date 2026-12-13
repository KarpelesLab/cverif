/* Assign stack slots to names captured from an outer scope. A later
 * match must see the count produced by the previous inner loop. */
struct entry {
    unsigned char flags, kind;
    unsigned short slot;
    unsigned name;
};
struct scope {
    unsigned short count;
    struct entry *entries;
};

unsigned assign_slots(struct scope *inner, const struct scope *outer) {
    unsigned next = 0;
    for (unsigned i = 0; i < outer->count; ++i) {
        const struct entry *from = &outer->entries[i];
        if (!(from->flags & 1)) {
            continue;
        }
#if MUTANT == 2
        unsigned base = next;
#endif
        for (unsigned j = 0; j < inner->count; ++j) {
            struct entry *to = &inner->entries[j];
            if (to->kind == 2 && to->name == from->name) {
#if MUTANT == 1
                to->slot = next + 1;
#elif MUTANT == 2
                to->slot = next - base;
#else
                to->slot = next;
#endif
                ++next;
            }
        }
    }
    return next;
}
