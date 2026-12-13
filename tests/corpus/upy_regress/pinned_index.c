/* A callee initializes the scratch space before GCC reuses the register
 * holding the zero error code as the loop index. */
struct workspace { unsigned data[36]; };
extern void init_workspace(struct workspace *);

void copy_words(unsigned *status, unsigned n, unsigned *out, unsigned *in) {
    struct workspace space;
    init_workspace(&space);
    if (*status == 0) {
        for (unsigned i = 0; i < n; i++) {
            if (in[i]) {
#if MUTANT
                out[i] = in[i] + 2;
#else
                out[i] = in[i] + 1;
#endif
            }
        }
    }
}
