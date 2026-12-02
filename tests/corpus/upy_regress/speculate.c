/* Shapes GCC produces at -O2 from an interpreter's object model. */

/* A sink reached through a pointer.  The compiler guesses which function the pointer is,
 * tests for it and runs a copy of that function inline. */
struct sink {
    void *data;
    void (*put)(void *data, const char *text, unsigned len);
};

void port_send(const char *text, unsigned len);

static void port_put(void *data, const char *text, unsigned len) {
    (void)data;
    port_send(text, len);
}

const struct sink port_sink = {0, port_put};

unsigned put_text(const struct sink *out, const char *text, unsigned len) {
    if (len) {
        out->put(out->data, text, len);
    }
    return len;
}

unsigned put_twice(const struct sink *out, const char *text, unsigned len) {
    out->put(out->data, text, len);
    out->put(out->data, text, len);
    return 2 * len;
}

/* A search that may leave its result null, and a caller that uses the result regardless:
 * the compiler turns the paths where it is null into a trap. */
struct kind {
    unsigned short flags;
    unsigned char make;
    unsigned char parent;
    const void *slots[];
};

struct inst {
    const struct kind *kind;
    void *sub[1];
};

const struct kind root_kind = {0x200, 0, 0};

typedef void *(*make_fn)(const struct kind *, unsigned);

static int count_bases(const struct kind *k, const struct kind **last) {
    for (;;) {
        if (k == &root_kind) {
            return 0;
        } else if (!(k->flags & 0x200)) {
            *last = k;
            return 1;
        } else if (k->parent == 0) {
            return 0;
        } else {
            k = k->slots[k->parent - 1];
        }
    }
}

void *init_base(unsigned n, struct inst *self) {
    const struct kind *base = 0;
    count_bases(self->kind, &base);
    self->sub[0] = ((make_fn)base->slots[base->make - 1])(base, n - 1);
    return 0;
}

/* The same without a loop. */
static void pick(const struct inst *self, const struct kind **out) {
    if (self->kind != &root_kind) {
        *out = self->kind;
    }
}

unsigned kind_flags(const struct inst *self) {
    const struct kind *k = 0;
    pick(self, &k);
    return k->flags;
}
