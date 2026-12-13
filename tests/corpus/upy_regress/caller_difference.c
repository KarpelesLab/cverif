/* A list walk in an inlined callee separates the count and use of
 * selected items. On the empty path, all three counts are zero. */
struct node { struct node *next; };
extern unsigned length(void);
extern unsigned select_item(unsigned i);
extern void emit(unsigned i);
extern void put(struct node *p);

static inline void link_tail(struct node *head, struct node *item) {
    while (head->next) {
        head = head->next;
    }
    head->next = item;
}

unsigned process(struct node *head, struct node *item) {
    unsigned n = length();
    unsigned skipped = 0;
    for (unsigned i = 0; i < n; ++i) {
        if (select_item(i)) {
#if MUTANT == 2
            skipped += 2;
#else
            ++skipped;
#endif
        } else {
            put(item);
        }
    }
    if (head) {
        link_tail(head, item);
    }
#if MUTANT == 1
    for (unsigned i = 0; i < n; ++i) {
#else
    for (unsigned i = 0; i < n - skipped; ++i) {
#endif
        emit(i);
    }
    return skipped;
}
