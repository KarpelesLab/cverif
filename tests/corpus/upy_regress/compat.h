/* A structure both units declare: each has a type of its own for it. */
struct job {
    int id;
    int (*run)(struct job *);
};

int run_double(struct job *j);
int dispatch(struct job *j);
