/* A structure both units declare: each has a type of its own for it. */
struct job {
    int id;
    int (*run)(struct job *);
};

int run_double(struct job *j);
int dispatch(struct job *j);

struct schedule {
    unsigned count;
    struct job waiting[2];
};

union holder {
    struct job job;
    int id;
};

extern const struct job doubler;
extern const struct schedule queue;
extern const union holder spare;
