/* A fixed private stack object borrowed by a helper does not make an
 * unrelated global secret. Its bytes, and every alias, stay secret. */
#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

typedef struct { unsigned key, other; } Record;
typedef struct { const unsigned *p; } Holder;

volatile unsigned sink;
unsigned global;
const unsigned *saved;

NI void consume(const Record *r)
{
    if (global) sink = r->key;
}

void entry(unsigned key)
{
    Record r = {key, 1};
    consume(&r);
}

NI void direct(const Record *r)
{
    if (r->key) sink = 1;
}

void leak_direct(unsigned key)
{
    Record r = {key, 1};
    direct(&r);
}

NI void through_pointer(const Record *r, const unsigned *p)
{
    if (*p) sink = r->other;
}

void leak_offset(unsigned key)
{
    Record r = {1, key};
    through_pointer(&r, &r.other);
}

void leak_overlap(unsigned key)
{
    Record r = {key, 1};
    through_pointer(&r, &r.key);
}

NI void through_integer(const Record *r, unsigned addr)
{
    if (*(unsigned *)addr) sink = r->other;
}

void leak_integer(unsigned key)
{
    Record r = {key, 1};
    through_integer(&r, (unsigned)&r.key);
}

NI void through_holder(const Record *r, const Holder *h)
{
    if (*h->p) sink = r->other;
}

void leak_holder(unsigned key)
{
    Record r = {key, 1};
    Holder h = {&r.key};
    through_holder(&r, &h);
}

NI void retain(const unsigned *p) { saved = p; }

NI void through_saved(const Record *r)
{
    if (*saved) sink = r->other;
}

void leak_saved(unsigned key)
{
    Record r = {key, 1};
    retain(&r.key);
    through_saved(&r);
}

void leak_global(unsigned key)
{
    Record r = {key, 1};
    global = key;
    consume(&r);
}

NI void write_other(Record *r)
{
    r->other = r->key;
}

void leak_after_return(unsigned key)
{
    Record r = {key, 0};
    write_other(&r);
    if (r.other) sink = 1;
}
