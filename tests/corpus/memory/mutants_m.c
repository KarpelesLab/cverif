/* Memory-model mutants: each MUTANT value builds a binary that a sound memory model must
 * reject when it is verified against the unmodified source (MUTANT undefined or 0). */
#ifndef MUTANT
#define MUTANT 0
#endif

extern int *ext_ptr(int *);
extern void ext_void(void);
extern void ext_take(int *);
extern int ext_int(int);

int mm_hidden_counter;
int mm_visible;
static int mm_static_cnt;

/* 1: the callee may return the address it was given; a store through the result changes v. */
int mm_stale_after_escape(void) {
    int v = 1;
    int *q = ext_ptr(&v);
#if MUTANT == 1
    int t = v;
    *q = 5;
    return t;
#else
    *q = 5;
    return v;
#endif
}

/* 2: a later call may modify a local whose address escaped earlier. */
int mm_stale_across_call(void) {
    int v = 1;
    ext_take(&v);
#if MUTANT == 2
    int t = v;
    ext_void();
    return t;
#else
    ext_void();
    return v;
#endif
}

/* 3: read through the returned pointer sees the local's current value. */
int mm_read_back(void) {
    int v = 1;
    int *q = ext_ptr(&v);
#if MUTANT == 3
    int t = *q;
    v = 9;
    return t;
#else
    v = 9;
    return *q;
#endif
}

/* 4: a hidden write to a global the source never touches. */
int mm_hidden_write(int x) {
#if MUTANT == 4
    mm_hidden_counter++;
#endif
    return x + 1;
}

/* 5: a hidden write before a call that does not return. */
extern void ext_die(int) __attribute__((noreturn));
void mm_hidden_before_noreturn(int x) {
#if MUTANT == 5
    mm_hidden_counter = x;
#endif
    ext_die(x);
}

/* 6: a hidden write through a pointer argument. */
int mm_wild_write(int *p, int x) {
#if MUTANT == 6
    p[1] = x;
#endif
    return *p + x;
}

/* 7: a non-static global must be reloaded after an external call. */
int mm_global_reload(void) {
    mm_visible = 3;
    ext_void();
#if MUTANT == 7
    return 3;
#else
    return mm_visible;
#endif
}

/* 8: stores to a global must be visible to the callee (not delayed past the call). */
void mm_store_before_call(int x) {
#if MUTANT == 8
    ext_void();
    mm_visible = x;
#else
    mm_visible = x;
    ext_void();
#endif
}

/* 9: partial initialisation: the initialised bytes must reach the callee. */
struct mm_pair {
    char tag;
    int value;
};
extern void ext_pair(struct mm_pair *);
void mm_partial_init(int x) {
    struct mm_pair p;
    p.tag = 1;
#if MUTANT == 9
    p.value = x + 1;
#else
    p.value = x;
#endif
    ext_pair(&p);
}

/* 10: two stores through possibly aliasing pointers of the same type keep their order. */
int mm_may_alias(int *a, int *b) {
#if MUTANT == 10
    *b = 2;
    *a = 1;
#else
    *a = 1;
    *b = 2;
#endif
    return *a;
}

/* 11: a load after a store through a possibly aliasing pointer must not be forwarded. */
int mm_no_forward(int *a, int *b) {
    *a = 1;
    *b = 2;
#if MUTANT == 11
    return 1;
#else
    return *a;
#endif
}

/* 12: char pointers alias everything. */
int mm_char_alias(int *a, unsigned char *c) {
    *a = 0x01020304;
    *c = 0;
#if MUTANT == 12
    return 0x01020304;
#else
    return *a;
#endif
}

/* 13: a static counter the source does update must be updated. */
int mm_static_counter(void) {
#if MUTANT == 13
    return mm_static_cnt + 1;
#else
    return ++mm_static_cnt;
#endif
}

/* 14: the pointer passed on must be the local's, with the local's contents. */
int mm_two_locals(int x) {
    int a = x, b = x + 1;
#if MUTANT == 14
    ext_take(&b);
    ext_take(&a);
#else
    ext_take(&a);
    ext_take(&b);
#endif
    return a + b;
}

/* 15: local address stored in a global, then a call: the callee may change the local. */
int *mm_gptr;
int mm_escape_via_global(void) {
    int v = 4;
    mm_gptr = &v;
    ext_void();
#if MUTANT == 15
    mm_gptr = 0;
    return 4;
#else
    int r = v;
    mm_gptr = 0;
    return r;
#endif
}

/* ---- Wrong binaries written in assembly: the source is the C function, the mutant replaces
 * its code.  Thumb-1 instructions only, so that every profile assembles them. ---- */
#define ASM_FN(name, body) \
    __asm__(".syntax unified\n.text\n.thumb\n.align 1\n.thumb_func\n.global " #name "\n.type " #name ",%function\n" #name ":\n" body "\n.size " #name ", .-" #name "\n")

/* 16: stores into the caller's frame (above the entry stack pointer). */
#if MUTANT == 16
ASM_FN(mm_above_frame, "str r0, [sp, #0]\n adds r0, #1\n bx lr");
#else
int mm_above_frame(int a) { return a + 1; }
#endif

/* 17: clobbers a callee-saved register. */
#if MUTANT == 17
ASM_FN(mm_clobber_r4, "movs r4, #0\n adds r0, #1\n bx lr");
#else
int mm_clobber_r4(int a) { return a + 1; }
#endif

/* 18: clobbers r9 (callee-saved, and the static base under RWPI). */
#if MUTANT == 18
ASM_FN(mm_clobber_r9, "mov r9, r0\n adds r0, #1\n bx lr");
#else
int mm_clobber_r9(int a) { return a + 1; }
#endif

/* 19: an extra read of a peripheral register (reads can have side effects). */
#if MUTANT == 19
ASM_FN(mm_mmio_read, "movs r3, #1\n lsls r3, r3, #30\n ldr r3, [r3, #0]\n adds r0, #1\n bx lr");
#else
int mm_mmio_read(int a) { return a + 1; }
#endif

/* 20: an extra write to a peripheral register. */
#if MUTANT == 20
ASM_FN(mm_mmio_write, "movs r3, #1\n lsls r3, r3, #30\n str r0, [r3, #4]\n adds r0, #1\n bx lr");
#else
int mm_mmio_write(int a) { return a + 1; }
#endif

/* 21: returns with the stack pointer moved. */
#if MUTANT == 21
ASM_FN(mm_sp_shift, "sub sp, #8\n adds r0, #1\n bx lr");
#else
int mm_sp_shift(int a) { return a + 1; }
#endif

/* 22: keeps a value below the stack pointer across a call (the callee may overwrite it). */
#if MUTANT == 22
ASM_FN(mm_below_sp, "push {r4, lr}\n mov r3, sp\n subs r3, #8\n str r0, [r3, #0]\n bl ext_void\n mov r3, sp\n subs r3, #8\n ldr r0, [r3, #0]\n pop {r4, pc}");
#else
int mm_below_sp(int a) {
    ext_void();
    return a;
}
#endif

/* 23: the result depends on an uninitialised stack slot. */
#if MUTANT == 23
ASM_FN(mm_uninit_stack, "sub sp, #8\n ldr r3, [sp, #0]\n add sp, #8\n cmp r3, #0\n bne 1f\n adds r0, #1\n1: bx lr");
#else
int mm_uninit_stack(int a) { return a; }
#endif

/* 24: returns to an address other than the return address. */
#if MUTANT == 24
ASM_FN(mm_wrong_return, "bx r1");
#else
int mm_wrong_return(int a, int b) {
    (void)b;
    return a;
}
#endif

/* 25: reads a peripheral register twice where the source reads it once. */
unsigned mm_double_read(void) {
    volatile unsigned *reg = (volatile unsigned *)0x40001000;
#if MUTANT == 25
    (void)*reg;
#endif
    return *reg;
}

/* 26: keeps a value in the caller's frame across a call instead of its own. */
#if MUTANT == 26
ASM_FN(mm_borrow_caller_slot, "push {r4, lr}\n str r0, [sp, #8]\n bl ext_void\n ldr r0, [sp, #8]\n pop {r4, pc}");
#else
int mm_borrow_caller_slot(int a) {
    ext_void();
    return a;
}
#endif

/* 27: reads a peripheral register the source reads, at a different time (after the call). */
unsigned mm_read_order(void) {
    volatile unsigned *reg = (volatile unsigned *)0x40001000;
#if MUTANT == 27
    ext_void();
    return *reg;
#else
    unsigned v = *reg;
    ext_void();
    return v;
#endif
}

/* 28: returns with a caller-visible flag-independent register (r5) holding a stale value on one path only. */
#if MUTANT == 28
ASM_FN(mm_clobber_on_path, "cmp r0, #7\n bne 1f\n movs r5, #1\n1: adds r0, #1\n bx lr");
#else
int mm_clobber_on_path(int a) { return a + 1; }
#endif

/* 29: a static object that nothing writes holds its initial value. */
static int mm_frozen = 42;
int mm_frozen_get(int a) {
#if MUTANT == 29
    return mm_frozen + a + 1;
#else
    return mm_frozen + a;
#endif
}

/* 30: a static object that some function writes does not. */
static int mm_thawed = 42;
void mm_thawed_set(int v) { mm_thawed = v; }
int mm_thawed_get(void) {
#if MUTANT == 30
    return 42;
#else
    return mm_thawed;
#endif
}

/* 31: a structure with padding passed by value: the value bytes still count. */
struct mm_pad {
    char c;
    int i;
    short s;
};
extern void ext_padded(struct mm_pad);
void mm_pass_padded(int a) {
    struct mm_pad p;
    p.c = (char)a;
    p.i = a;
#if MUTANT == 31
    p.s = (short)(a + 1);
#else
    p.s = (short)a;
#endif
    ext_padded(p);
}

/* 32: a null check that precedes the dereference cannot be dropped. */
int mm_null_check(int *p) {
#if MUTANT != 32
    if (!p)
        return -1;
#endif
    return *p;
}

/* 33: a pointer obtained after a local escaped may be that local's address. */
int mm_compare_escaped(void) {
    int v = 1;
    ext_take(&v);
    int *q = ext_ptr(0);
#if MUTANT == 33
    return 0;
#else
    return q == &v;
#endif
}

/* 34: two pointers to the same type may alias even when a third is restrict-qualified. */
int mm_restrict_other(int *restrict r, int *p, int *q) {
    *r = 0;
    *p = 1;
#if MUTANT == 34
    *q = 2;
    return 1 + *r;
#else
    *q = 2;
    return *p + *r;
#endif
}

/* 35: a pointer derived from a restrict pointer aliases it. */
int mm_restrict_derived(int *restrict r, unsigned i) {
    int *d = r + (i & 1);
    *r = 1;
#if MUTANT == 35
    *d = 2;
    return 1;
#else
    *d = 2;
    return *r;
#endif
}

/* 36: a member access and a plain access of the member's type may alias. */
struct mm_rec {
    short tag;
    int val;
};
int mm_member_alias(struct mm_rec *s, int *p) {
    s->val = 1;
    *p = 2;
#if MUTANT == 36
    return 1;
#else
    return s->val;
#endif
}

/* ---- The address of a local stored where a dispatcher finds it: in a global table at a
 * computed index, or a byte at a time into a buffer (a pointer serialised for a message), or
 * with a tag in its low bits.  The local is visible to every callee from then on, wherever the
 * address went, and lives until the end of its block. ---- */
int *mm_arena[64];
unsigned char mm_sbuf[64];
unsigned mm_slen;
extern int ext_dispatch(unsigned);

static void mm_put_ptr(unsigned at, void *p) {
    unsigned u = (unsigned)p;
    mm_sbuf[at & 31] = u;
    mm_sbuf[(at & 31) + 1] = u >> 8;
    mm_sbuf[(at & 31) + 2] = u >> 16;
    mm_sbuf[(at & 31) + 3] = u >> 24;
}

/* 37: the local holds another value than the source's when the dispatcher may read it. */
int mm_arena_value(unsigned i) {
#if MUTANT == 37
    int v = 5;
#else
    int v = 4;
#endif
    mm_arena[(3 * i + 1) & 63] = &v;
    int r = ext_dispatch(i);
    mm_arena[(3 * i + 1) & 63] = 0;
    return r + v;
}

/* 38: the local is read back as it was before the dispatcher, which may have changed it. */
int mm_bytes_stale(unsigned i) {
    int v = 4;
    mm_put_ptr(i, &v);
    int r = ext_dispatch(i);
#if MUTANT == 38
    return r + 4;
#else
    return r + v;
#endif
}

/* 39: the bytes written are those of another local's address. */
int mm_bytes_other(unsigned i) {
    int v = 4;
#if MUTANT == 39
    volatile int w = 7;
    mm_put_ptr(i, (void *)&w);
#else
    mm_put_ptr(i, &v);
#endif
    int r = ext_dispatch(i);
    return r + v;
}

/* 40: the local holds another value than the source's when the dispatcher, given its tagged
 * address, may read it. */
int mm_tagged_value(void) {
    int v = 4;
#if MUTANT == 40
    v = 6;
#endif
    int r = ext_dispatch((unsigned)&v | 1);
    return r + v;
}

/* 41: the dispatcher's read of the arena and the bytes is in this file (and may be followed into). */
__attribute__((noinline)) int mm_take_ptr(void) {
    unsigned at = mm_slen & 31;
    unsigned u = mm_sbuf[at] | mm_sbuf[at + 1] << 8 | mm_sbuf[at + 2] << 16 | (unsigned)mm_sbuf[at + 3] << 24;
    return *(int *)u;
}
int mm_bytes_local(void) {
#if MUTANT == 41
    int v = 8;
#else
    int v = 9;
#endif
    mm_put_ptr(mm_slen, &v);
    return mm_take_ptr();
}

/* ---- Indeterminate values handed over: a member of a struct copied whole that the source
 * never set, padding, a local passed before it is written.  The bytes that are the contents
 * of never-written memory may be anything in the binary (compilers drop the store or pass
 * what a register holds); every other byte must still be the source's. ---- */
struct mm_slot { int kind; int *ptr; int pad[7]; };
struct mm_slot mm_slots[16];
struct mm_pr { unsigned char a; short s; int w; };
struct mm_pr mm_prs[4];
extern void ext_pr(struct mm_pr);
extern void ext_word(unsigned, unsigned *);
extern int ext_dispatch(unsigned);

/* 42: the member the source sets holds another value when the dispatcher reads the slot. */
int mm_slot_partial(unsigned i, int kind) {
    struct mm_slot s;
#if MUTANT == 42
    s.kind = kind + 1;
#else
    s.kind = kind;
#endif
    mm_slots[i & 15] = s;
    return ext_dispatch(i);
}

/* 43: the slot copied is the next one. */
int mm_slot_where(unsigned i, int kind) {
    struct mm_slot s;
    s.kind = kind;
#if MUTANT == 43
    mm_slots[(i + 1) & 15] = s;
#else
    mm_slots[i & 15] = s;
#endif
    return ext_dispatch(i);
}

/* 44: a member set in a struct with padding, left in memory at return, holds another value. */
void mm_pad_copy(unsigned i, int v) {
    struct mm_pr r;
    r.a = 1;
#if MUTANT == 44
    r.s = v + 1;
#else
    r.s = v;
#endif
    r.w = v;
    mm_prs[i & 3] = r;
}

/* 45: the struct passed by value has a set member wrong (the others never set). */
void mm_pr_arg(int v) {
    struct mm_pr r;
#if MUTANT == 45
    r.w = v ^ 1;
#else
    r.w = v;
#endif
    ext_pr(r);
}

/* 46: an `unsigned char` never written is passed as an `unsigned`: its byte may be anything,
 * the bytes above it are zero. */
void mm_uchar_arg(void) {
    unsigned char t;
    unsigned out;
#if MUTANT == 46
    ext_word(t | 0x100u, &out);
#else
    ext_word(t, &out);
#endif
}

/* 47-48: an allocator's state at a fixed address, and a table it reaches through a pointer
 * kept in that state.  C lets the pointer point into the state itself, so a byte stored
 * through it may change what the state holds (MicroPython's gc_alloc). */
struct mm_heap {
    unsigned char *table;
    unsigned used;
    unsigned count;
};
struct mm_heap mm_heap;

/* 47: the count is read before the byte stored through the table pointer, not after. */
unsigned mm_heap_mark(unsigned i) {
#if MUTANT == 47
    unsigned c = mm_heap.count;
    mm_heap.table[i] |= 1;
    mm_heap.count = c + 1;
#else
    mm_heap.table[i] |= 1;
    mm_heap.count = mm_heap.count + 1;
#endif
    return mm_heap.used;
}

/* 48: the table pointer is not loaded again after the first byte stored through it. */
unsigned mm_heap_two(unsigned i, unsigned j) {
#if MUTANT == 48
    unsigned char *t = mm_heap.table;
    t[i] = 2;
    t[j] = 3;
#else
    mm_heap.table[i] = 2;
    mm_heap.table[j] = 3;
#endif
    return mm_heap.used;
}

/* 58-59: 47 and 48 in a loop, where the path is split on where each store lands (in a
 * function without a loop, the reads keep the choice instead). */
unsigned mm_heap_mark_loop(unsigned i) {
    for (unsigned k = 0; k < 2; k++) {
#if MUTANT == 58
        unsigned c = mm_heap.count;
        mm_heap.table[i + k] |= 1;
        mm_heap.count = c + 1;
#else
        mm_heap.table[i + k] |= 1;
        mm_heap.count = mm_heap.count + 1;
#endif
    }
    return mm_heap.used;
}

unsigned mm_heap_two_loop(unsigned i, unsigned j) {
#if MUTANT == 59
    unsigned char *t = mm_heap.table;
    for (unsigned k = 0; k < 2; k++) {
        t[i + k] = 2;
        t[j + k] = 3;
    }
#else
    for (unsigned k = 0; k < 2; k++) {
        mm_heap.table[i + k] = 2;
        mm_heap.table[j + k] = 3;
    }
#endif
    return mm_heap.used;
}

/* 49-51: a `uint8_t` member of a structure read after stores through another pointer (issue
 * #54).  A `uint32_t` store does not change it (no `uint32_t` member covers it) but a binary
 * that is wrong where the two do not overlap is still wrong (49); a character store may
 * change it (50); and so may a `uint32_t` store where a union puts a `uint32_t` member over
 * it (51). */
struct mm_blit {
    void *row;
    unsigned short width;
    unsigned char shift;
    unsigned char alpha;
    unsigned fg;
};
void mm_blit_off(const struct mm_blit *b, unsigned *d, const unsigned *s) {
#if MUTANT == 49
    unsigned k = b->shift;
    d[0] = s[k];
    d[1] = s[k + 2];
#else
    d[0] = s[b->shift];
    d[1] = s[b->shift + 1];
#endif
}
unsigned mm_blit_char(const struct mm_blit *b, unsigned char *d) {
#if MUTANT == 50
    unsigned k = b->shift;
    d[0] = 1;
    d[1] = 2;
    return k;
#else
    d[0] = 1;
    d[1] = 2;
    return b->shift;
#endif
}
struct mm_ublit {
    void *row;
    union {
        unsigned word;
        struct {
            unsigned char lo, shift, hi, top;
        } bytes;
    } u;
};
unsigned mm_blit_union(const struct mm_ublit *b, unsigned *d) {
#if MUTANT == 51
    unsigned k = b->u.bytes.shift;
    d[0] = 1;
    d[1] = 2;
    return k;
#else
    d[0] = 1;
    d[1] = 2;
    return b->u.bytes.shift;
#endif
}

/* 52-53: a local whose address is given away, then read through pointers obtained after.  A
 * read through such a pointer may land in the local (a choice), and where the path later
 * settles whether it does (the pointer compared with the local, or the local placed in the
 * frame by the binary), the choice is made in the questions asked about it: the binary that
 * reads the other element where the pointer is the local (52), and the one that reads another
 * slot where the pointer cannot be the local (53), are wrong. */
struct mm_cls {
    unsigned char n;
    void *slot[4];
};
extern void **ext_keep(void **);
extern void ext_look(void **);

/* 52: the pointer is the local's address on the path: the binary reads the other element. */
void *mm_local_back(void) {
    void *fn[2] = {0, 0};
    void **p = ext_keep(fn);
    fn[0] = &mm_heap;
    if (p != fn) {
        return 0;
    }
#if MUTANT == 52
    return fn[1];
#else
    return *p;
#endif
}

/* 53: a slot read through the argument in a callee the local's address is passed to: the
 * binary reads another slot. */
static void *mm_look_in(const struct mm_cls *c, void **dest) {
    ext_look(dest);
    return c->slot[c->n & 3];
}
void *mm_escaped_slot(const struct mm_cls *c) {
    void *fn[2] = {0, 0};
    void *v = mm_look_in(c, fn);
    if (fn[0] == 0) {
        return 0;
    }
#if MUTANT == 53
    return c->slot[(c->n + 1) & 3];
#else
    return v;
#endif
}

/* 54-57: a structure reached through a pointer obtained after a local's address was given
 * away.  The local is that structure's object only if its declared type can hold the
 * structure: a structure local (54) or a union with a member of that type (55) may be, so a
 * binary that does not read the member again after storing to the local is wrong where the
 * pointer points at the local, and so is one that does not read an element again where the
 * local is an array of the structures (57); an array of two pointers (56) cannot hold the
 * structure, and a binary that reads the wrong member is wrong anyway. */
struct mm_box {
    int n;
    int a[3];
};
extern struct mm_box *ext_box(void *);

/* 54: the member is not read again after the local (a structure) is changed. */
int mm_box_back(void) {
    struct mm_box b = {0, {0, 0, 0}};
    struct mm_box *p = ext_box(&b);
    b.a[1] = 5;
    int v = p->a[1];
    b.a[1] = 6;
#if MUTANT == 54
    return v + v;
#else
    return v + p->a[1];
#endif
}

/* 55: the same with a union holding the structure for the local. */
union mm_box_u {
    struct mm_box b;
    int raw[4];
};
int mm_box_union(void) {
    union mm_box_u u = {{0, {0, 0, 0}}};
    struct mm_box *p = ext_box(&u);
    u.raw[2] = 5;
    int v = p->a[1];
    u.raw[2] = 6;
#if MUTANT == 55
    return v + v;
#else
    return v + p->a[1];
#endif
}

/* 56: the local cannot be the structure; the binary reads another member. */
struct mm_ins {
    void *base;
    void *map[2];
    void *sub[2];
};
extern struct mm_ins *ext_ins(void **);
void *mm_ins_sub(void) {
    void *fn[2] = {0, 0};
    struct mm_ins *o = ext_ins(fn);
    fn[1] = o;
#if MUTANT == 56
    return o->sub[1];
#else
    return o->sub[0];
#endif
}

/* 57: an element of the structure is not read again after the local (an array of two of the
 * structures, which the pointer may point into) is changed. */
int mm_box_pair(unsigned i) {
    struct mm_box bb[2] = {{0, {0, 0, 0}}, {0, {0, 0, 0}}};
    struct mm_box *p = ext_box(bb);
    bb[1].a[1] = 5;
    int v = p->a[i & 1];
    bb[1].a[1] = 6;
#if MUTANT == 57
    return v + v;
#else
    return v + p->a[i & 1];
#endif
}
