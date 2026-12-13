/* The call after the loop can change the tree. Following the pointers
 * speculatively at the loop head has to consider the exposed buffer at
 * every step, without finding the value the machine reads after refresh. */
struct node {
    struct node *left, *right;
    unsigned value;
};

extern struct node *root(unsigned *scratch);
extern void refresh(void);

unsigned tree_sum(unsigned n, unsigned x) {
    unsigned scratch[12];
    struct node *p = root(scratch);
    unsigned sum = 0;
    while (n--) {
        sum += x;
        x += 1;
    }
    refresh();
    return sum + p->left->left->left->value
        + p->left->left->right->value
        + p->left->right->left->value
        + p->left->right->right->value
        + p->right->left->left->value
        + p->right->left->right->value
        + p->right->right->left->value
#if MUTANT
        + p->right->right->left->value;
#else
        + p->right->right->right->value;
#endif
}
