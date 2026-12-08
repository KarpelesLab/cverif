/* Accesses whose alignment the source does or does not promise (see tests/align.rs). */

struct __attribute__((packed)) P {
    char c;
    int x;
    short h;
};

typedef struct __attribute__((packed)) {
    int a, b, delay;
} Config;

/* A packed member: no alignment promised. */
int packed_get(struct P *p) { return p->x; }
void packed_set(struct P *p, int v) { p->x = v; }
int packed_half(struct P *p) { return p->h; }

/* Members of a structure of alignment 1. */
int config_delay(Config *c) { return c->delay; }
int config_sum(Config *c) { return c->a + c->b; }

/* The bytes of a character buffer. */
unsigned buf_word(const unsigned char *b) {
    return b[0] | b[1] << 8 | b[2] << 16 | (unsigned)b[3] << 24;
}

/* Accesses as int: the address is a multiple of 4 wherever the source is defined. */
int int_get(int *p) { return p[2]; }
int cast_get(const char *p) { return *(const int *)p; }
void int_copy(int *d, const int *s) {
    int a = s[0], b = s[1];
    d[0] = a;
    d[1] = b;
}

/* Elements of an array member of a packed structure: no alignment promised either. */
struct __attribute__((packed)) S {
    char c;
    unsigned short v[8];
    int w;
};
unsigned pa_get(struct S *s, unsigned i) { return s->v[i]; }
void pa_clear(struct S *s, unsigned n) {
    for (unsigned i = 0; i < n; i++)
        s->v[i] = 0;
}
int pa_last(struct S *s) { return s->w; }

/* A structure type given alignment 1 by a typedef: as for `Config`. */
typedef struct {
    int a, b, delay;
} Cfg __attribute__((aligned(1)));
int cfg_delay(Cfg *c) { return c->delay; }
