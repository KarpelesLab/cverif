/* What compilers do with accesses through lvalues of different types (-fstrict-aliasing,
 * the default at -O2 and -Os), and with side effects the language leaves unordered.
 *
 * The functions are correct C; the code clang and GCC generate for them performs the
 * stores and loads in another order than written, which is only the same thing if the
 * pointers of different types do not designate the same memory.
 *
 * MUTANT n changes one function so that its binary differs from the source built without
 * it in a way no aliasing rule excuses. */

typedef unsigned int word;
typedef void *obj_t;

struct trace {
    void *base;
    unsigned short flags;
    unsigned short len;
    word *data;
};

/* Two stores of different types (a word and a pointer): clang stores `*values` first. */
void trace_get(const struct trace *t, word *n, word **values) {
    if (t->data == 0) {
        *n = 0;
        *values = 0;
    } else {
        *n = t->len;
        *values = t->data;
    }
}

struct kind {
    void *base;
    unsigned short flags;
    unsigned short pad;
};

#define KIND_BINDS 0x20
#define KIND_BUILTIN 0x40
#define KIND_INSTANCE 0x200

/* A store of a pointer written after a load of a 16-bit field: clang moves the store of
 * dest[0] above the load of kind->flags. */
void bind(obj_t self, const struct kind *kind, obj_t member, obj_t *dest) {
    const struct kind *mk = *(const struct kind **)member;
    if (mk->flags & KIND_BINDS) {
        if (mk->flags & KIND_BUILTIN) {
            if (kind->flags & KIND_INSTANCE) {
                dest[0] = member;
            } else {
                dest[0] = member;
                dest[1] = self;
            }
        } else {
            dest[0] = member;
            dest[1] = self;
        }
    } else {
        dest[0] = member;
    }
}

struct port {
    word (*read)(obj_t, void *, word, int *);
    word (*write)(obj_t, void *, word, int *);
};

/* A pointer to function loaded before an int is stored and used after it: clang loads it
 * after the store. */
word transfer(obj_t stream, const struct port *p, void *buf, word size, int *err, unsigned char flags) {
    word (*io)(obj_t, void *, word, int *);
    if (flags & 2) {
        io = p->write;
    } else {
        io = p->read;
    }
    *err = 0;
    return io(stream, buf, size, err);
}

struct list {
    void *base;
    word alloc;
    word len;
    obj_t *items;
};

/* Two side effects the language does not order: the store to items[len] and the
 * increment of len (C11 6.5p2).  Compilers pick either order. */
void append(struct list *l, obj_t item) {
    l->items[l->len++] = item;
}

/* The same with one type on both sides: undefined all the same if they overlap. */
void push(word *stack, word *top, word v) {
    stack[(*top)++] = v;
}

/* The function designator and the arguments of a call, in any order (C11 6.5.2.2p10):
 * clang loads the pointer before it calls get_int for an argument, which may change it
 * (MicroPython's stream_ioctl).  The call before is sequenced: the pointer may not be
 * loaded ahead of it. */
struct stream {
    word (*op)(struct stream *s, word arg);
};
extern word get_int(word x);
extern void touch(struct stream *s);
word designator_first(struct stream *s, word x) {
#if MUTANT == 8
    word (*op)(struct stream *, word) = s->op;
    touch(s);
    return op(s, get_int(x));
#else
    touch(s);
    return s->op(s, get_int(x));
#endif
}

/* A local whose address a callee is given, and pointers of unknown origin read after it:
 * they may point into the local, and an aligned word read starting inside it ends inside
 * it, short of the registers the binary saved just after it. */
struct buffer {
    void *p;
    word len;
    word kind;
};
extern int get_buffer(word obj, struct buffer *b);
word through_buffer(struct stream **sp, word obj) {
    struct buffer b;
    word v = 0;
    if (get_buffer(obj, &b)) {
        v = (word)b.p;
    }
#if MUTANT == 9
    return (*sp)->op(*sp, v + 1);
#else
    return (*sp)->op(*sp, v);
#endif
}

/* ---- what no rule excuses ------------------------------------------------------- */

/* Two stores of one type: the second wins if the pointers are equal. */
void two_words(word *a, word *b) {
#if MUTANT == 1
    *b = 2;
    *a = 1;
#else
    *a = 1;
    *b = 2;
#endif
}

/* A load and a store of one type. */
word swap_in(word *p, const word *q, word x) {
#if MUTANT == 2
    *p = x;
    return *q;
#else
    word v = *q;
    *p = x;
    return v;
#endif
}

/* A character lvalue may access anything. */
void word_and_byte(word *n, unsigned char *c, word len) {
#if MUTANT == 3
    *c = 1;
    *n = len;
#else
    *n = len;
    *c = 1;
#endif
}

/* A load through a character lvalue and a store of a word. */
word byte_then_word(const unsigned char *c, word *n, word v) {
#if MUTANT == 4
    *n = v;
    return *c;
#else
    word r = *c;
    *n = v;
    return r;
#endif
}

union both {
    word w;
    float f;
};

/* Members of one union designate the same memory. */
void through_union(union both *a, union both *b) {
#if MUTANT == 5
    b->f = 2.0f;
    a->w = 1;
#else
    a->w = 1;
    b->f = 2.0f;
#endif
}

/* Signed and unsigned variants of one type are compatible lvalues. */
void signed_unsigned(int *a, word *b) {
#if MUTANT == 6
    *b = 2;
    *a = -1;
#else
    *a = -1;
    *b = 2;
#endif
}

/* Sequenced side effects: the increment is complete before the callee runs, and the
 * callee before the assignment. */
extern word pick(word);
void indexed_by_call(word *stack, word *top, word v) {
#if MUTANT == 7
    word i = pick(*top);
    stack[i] = v;
    *top += 1;
#else
    stack[pick((*top)++)] = v;
#endif
}

/* The first member can be addressed through a pointer to the innermost
 * structure or to its word, even beyond the alias search's depth limit. */
struct leaf {
    word value;
};
#define BOX(t) struct { t item; }
#define BOX4(t) BOX(BOX(BOX(BOX(t))))
typedef BOX4(BOX4(BOX4(BOX4(BOX(struct leaf))))) tree;
#define VALUE(p) ((p)->item.item.item.item.item.item.item.item.item.item.item.item.item.item.item.item.item.value)

word deep_record(tree *p, struct leaf *q) {
    VALUE(p) = 1;
    q->value = 2;
#if MUTANT == 10
    return 1;
#else
    return VALUE(p);
#endif
}

word deep_scalar(tree *p, word *q) {
    VALUE(p) = 1;
    *q = 2;
#if MUTANT == 11
    return 1;
#else
    return VALUE(p);
#endif
}
