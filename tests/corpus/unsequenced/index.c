/* `*d = s->items[--s->top]`: the count is stored (a side effect of finding the element), the
   element is read, and the assignment stores it.  C sequences the read before the
   assignment's store and nothing else of the three (C11 6.5p2, 6.5.16p3): the count is
   stored first, between the two, or last.  The count is an `unsigned`, the element a
   pointer: two scalar types of one size. */
typedef struct node *node_t;
struct stack {
    unsigned top;
    node_t *items;
};
void pop(struct stack *s, node_t *d) { *d = s->items[--s->top]; }
