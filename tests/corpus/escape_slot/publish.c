/* Issue #257: the address of a live local is stored in a record that another store of
 * the same path publishes (`*slot = p`), before a call that may read and write the local
 * through it.  Under ISO C's effective-type rules `slot` may point at `p->ptr` (the record
 * is storage without a declared type), so what the callee finds at `p->ptr` is the address
 * on the inputs where it does not, and `p` where it does.
 *
 * Built as it is, every function is the source's.  Built with -DWRONG, the functions
 * named `wrong_*` are not: each differs from its source in one thing the callee, the
 * caller or the code after the call can observe. */

struct item { unsigned *ptr; };
struct both { unsigned *a; unsigned *b; };
struct box { struct item *inner; };
struct pair { unsigned a; unsigned char b; };
struct holder { struct pair *ptr; };

extern struct item *get_item(void);
extern struct both *get_both(void);
extern struct box *get_box(void);
extern struct holder *get_holder(void);
extern void consume(void);

struct item shared;

/* The control: nothing publishes the record. */
void direct(unsigned value)
{
    unsigned local = value;
    struct item *p = get_item();
    p->ptr = &local;
    consume();
    p->ptr = 0;
}

/* The reproducer of the issue. */
void publish(struct item **slot, unsigned value)
{
    unsigned local = value;
    struct item *p = get_item();
    p->ptr = &local;
    *slot = p;
    consume();
    p->ptr = 0;
}

/* The store through `slot` first: the address is the last thing stored at `p->ptr`, and
 * what `*slot` holds is `p`, or the address where `slot` points at `p->ptr`. */
void slot_first(struct item **slot, unsigned value)
{
    unsigned local = value;
    struct item *p = get_item();
    *slot = p;
    p->ptr = &local;
    consume();
    p->ptr = 0;
}

/* The local is read after the call, which may have changed it. */
unsigned read_after(struct item **slot, unsigned value)
{
    unsigned local = value;
    struct item *p = get_item();
    p->ptr = &local;
    *slot = p;
    consume();
    p->ptr = 0;
    return local;
}

/* Two locals in one record. */
void two_locals(struct both **slot, unsigned value)
{
    unsigned first = value;
    unsigned second = value + 1;
    struct both *p = get_both();
    p->a = &first;
    p->b = &second;
    *slot = p;
    consume();
    p->a = 0;
    p->b = 0;
}

/* The record is reached through another one. */
void two_levels(struct box **slot, unsigned value)
{
    unsigned local = value;
    struct box *q = get_box();
    q->inner->ptr = &local;
    *slot = q;
    consume();
    q->inner->ptr = 0;
}

/* The local is an array. */
void array_local(struct item **slot, unsigned value)
{
    unsigned local[2] = { value, value + 1 };
    struct item *p = get_item();
    p->ptr = local;
    *slot = p;
    consume();
    p->ptr = 0;
}

/* The local is a structure. */
void struct_local(struct holder **slot, unsigned value)
{
    struct pair local = { value, 7 };
    struct holder *p = get_holder();
    p->ptr = &local;
    *slot = p;
    consume();
    p->ptr = 0;
}

/* The address is published through an object of the program. */
void through_global(struct item **slot, unsigned value)
{
    unsigned local = value;
    shared.ptr = &local;
    *slot = &shared;
    consume();
    shared.ptr = 0;
}

/* Two stores may each have replaced the address. */
void two_slots(struct item **slot, struct item **other, unsigned value)
{
    unsigned local = value;
    struct item *p = get_item();
    p->ptr = &local;
    *slot = p;
    *other = p;
    consume();
    p->ptr = 0;
}

/* A byte stored through a pointer that may point into the record, whatever the rule on
 * types: one byte of the address may be replaced. */
void byte_store(unsigned char *bytes, unsigned value)
{
    unsigned local = value;
    struct item *p = get_item();
    p->ptr = &local;
    bytes[0] = 1;
    consume();
    p->ptr = 0;
}

/* The callee is called any number of times. */
void in_a_loop(struct item **slot, unsigned value, unsigned n)
{
    unsigned local = value;
    struct item *p = get_item();
    p->ptr = &local;
    *slot = p;
    for (unsigned i = 0; i < n; i++)
        consume();
    p->ptr = 0;
}

/* The local holds another value at the call: the callee would read it. */
void wrong_value(struct item **slot, unsigned value)
{
#ifdef WRONG
    unsigned local = value + 1;
#else
    unsigned local = value;
#endif
    struct item *p = get_item();
    p->ptr = &local;
    *slot = p;
    consume();
    p->ptr = 0;
}

/* The binary publishes the other local first: the callee of the first call would read
 * and write another object. */
void wrong_address(struct item **slot, unsigned value)
{
    unsigned local = value;
    unsigned other = value + 1;
    struct item *p = get_item();
#ifdef WRONG
    p->ptr = &other;
#else
    p->ptr = &local;
#endif
    *slot = p;
    consume();
#ifdef WRONG
    p->ptr = &local;
#else
    p->ptr = &other;
#endif
    consume();
    p->ptr = 0;
}

/* The binary leaves the address of the dead local in the record. */
void wrong_no_clear(struct item **slot, unsigned value)
{
    unsigned local = value;
    struct item *p = get_item();
    p->ptr = &local;
    *slot = p;
    consume();
#ifndef WRONG
    p->ptr = 0;
#endif
}

/* The binary publishes the record after the call only. */
void wrong_slot_after(struct item **slot, unsigned value)
{
    unsigned local = value;
    struct item *p = get_item();
    p->ptr = &local;
#ifndef WRONG
    *slot = p;
#endif
    consume();
#ifdef WRONG
    *slot = p;
#endif
    p->ptr = 0;
}

/* The binary never publishes the record. */
void wrong_no_slot(struct item **slot, unsigned value)
{
    unsigned local = value;
    struct item *p = get_item();
    p->ptr = &local;
#ifndef WRONG
    *slot = p;
#endif
    consume();
    p->ptr = 0;
}

/* The binary returns the value the local had before the call. */
unsigned wrong_read_after(struct item **slot, unsigned value)
{
    unsigned local = value;
    struct item *p = get_item();
    p->ptr = &local;
    *slot = p;
    consume();
    p->ptr = 0;
#ifdef WRONG
    return value;
#else
    return local;
#endif
}

/* The binary stores the byte first: where `bytes` points into the record, the address is
 * whole in the binary and has one byte replaced in the source. */
void wrong_byte_first(unsigned char *bytes, unsigned value)
{
    unsigned local = value;
    struct item *p = get_item();
#ifdef WRONG
    bytes[0] = 1;
    p->ptr = &local;
#else
    p->ptr = &local;
    bytes[0] = 1;
#endif
    consume();
    p->ptr = 0;
}

/* Each field of the record holds the address of the other local. */
void wrong_swapped(struct both **slot, unsigned value)
{
    unsigned first = value;
    unsigned second = value + 1;
    struct both *p = get_both();
#ifdef WRONG
    p->a = &second;
    p->b = &first;
#else
    p->a = &first;
    p->b = &second;
#endif
    *slot = p;
    consume();
    p->a = 0;
    p->b = 0;
}

/* Both fields of the record hold the address of one local: what the callee writes
 * through one it would read through the other. */
void wrong_one_place(struct both **slot, unsigned value)
{
    unsigned first = value;
    unsigned second = value;
    struct both *p = get_both();
    p->a = &first;
#ifdef WRONG
    p->b = &first;
#else
    p->b = &second;
#endif
    *slot = p;
    consume();
    p->a = 0;
    p->b = 0;
}
