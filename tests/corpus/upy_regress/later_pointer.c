struct workspace { unsigned data[32]; };
struct pair { unsigned first, second; struct pair *next; };
extern void init_workspace(struct workspace *);
extern struct pair *get_pair(void);

unsigned sum_then_pair(unsigned n, const unsigned *in) {
    unsigned total = 0;
    {
        struct workspace space;
        init_workspace(&space);
        for (unsigned i = 0; i < n; i++) {
#if MUTANT == 1
            total += in[i] + 1;
#else
            total += in[i];
#endif
        }
    }
    struct pair *p = get_pair();
#if MUTANT == 2
    return total + p->first + p->next->first + p->next->next->first;
#else
    return total + p->first + p->next->second + p->next->next->first;
#endif
}
