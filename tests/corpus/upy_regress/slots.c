/* Calls through a table of constant type descriptors: each descriptor has a one-based
 * slot index and an array of handlers.  Every handler a descriptor can name is a function
 * of this program, so the path "the pointer is none of the known functions" is infeasible;
 * it used to be reported as "binary returns without calling <indirect call>". */

typedef struct shape shape_t;
typedef int (*measure_fn)(const void *self, int scale);

struct shape {
    unsigned short flags;
    unsigned char slot_measure; /* 0: none, else index + 1 into slots */
    unsigned char slot_other;
    const void *slots[2];
};

static int measure_box(const void *self, int scale) {
    const int *d = self;
    return d[0] + 2 * scale;
}

static int measure_disc(const void *self, int scale) {
    const int *d = self;
    return d[0] * 3 + scale + 1;
}

const shape_t shape_box = {1, 1, 0, {measure_box, 0}};
const shape_t shape_disc = {2, 2, 1, {0, measure_disc}};
const shape_t shape_none = {3, 0, 0, {0, 0}};

static const shape_t *const by_tag[4] = {&shape_box, &shape_disc, &shape_none, &shape_none};

const shape_t *shape_of(unsigned tag) {
    return by_tag[tag & 3];
}

int measure(unsigned tag, const void *self, int scale) {
    const shape_t *s = shape_of(tag);
    if (s->slot_measure && ((measure_fn)s->slots[s->slot_measure - 1])(self, scale) == 0) {
        return 1;
    }
    return 0;
}

/* The same through a descriptor the caller provides: the target is unknown code. */
int measure_any(const shape_t *s, const void *self, int scale) {
    if (s->slot_measure) {
        return ((measure_fn)s->slots[s->slot_measure - 1])(self, scale);
    }
    return -1;
}
