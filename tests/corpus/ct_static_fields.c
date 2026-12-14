/* A helper receives a pointer into a static object whose first word holds
 * a secret. The addresses and byte count are public at the call (#74). */
typedef unsigned char byte;
typedef struct {
    unsigned state[16];
    unsigned count;
    byte *dest;
    byte data[128];
} Record;

extern void explicit_bzero(void *, unsigned);

#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

Record record;
byte scratch[128];
byte observed[8];

NI void clear(byte *p, unsigned n)
{
    explicit_bzero(p, n);
}

NI void init(Record *r)
{
    clear(r->dest, 16);
}

NI void update(Record *r)
{
    if (r->count) observed[r->count & 7] = 1;
}

void entry(const byte *key)
{
    record.state[0] = *key;
    record.dest = scratch;
    init(&record);
    update(&record);
}

void secret_count(const byte *key)
{
    record.count = *key;
    update(&record);
}

void secret_pointer(const byte *key)
{
    record.dest = scratch + (*key & 7);
    init(&record);
}

/* A store in the final word of a nested record lies beyond byte 256 of
 * the outer object. Only that word is secret after the call. */
typedef struct {
    byte pad[128];
    Record nested;
} Box;

NI void fill(Box *box, const byte *key)
{
    box->nested.data[127] = *key;
    box->nested.count = 0;
    box->nested.dest = scratch;
}

void local_entry(const byte *key)
{
    Box box;
    fill(&box, key);
    init(&box.nested);
    update(&box.nested);
}

NI void use_last(Record *r)
{
    observed[r->data[127] & 7] = 1;
}

void secret_last(const byte *key)
{
    Box box;
    fill(&box, key);
    use_last(&box.nested);
}

/* A wrapper checked with the entire box secret might also be called
 * with a public box. Only the nested byte is written in either case. */
NI void store_last(byte *p, const byte *key)
{
    p[127] = *key;
}

NI void wrapped(Box *box, const byte *key)
{
    store_last(box->nested.data, key);
}

void wrapped_entry(const byte *key)
{
    Box box;
    box.nested.count = 0;
    wrapped(&box, key);
    update(&box.nested);
}

void wrapped_secret(const byte *key)
{
    Box box;
    box.nested.data[124] = box.nested.data[125] = 0;
    box.nested.data[126] = box.nested.data[127] = 0;
    wrapped(&box, key);
    use_last(&box.nested);
}

/* Entry secrets are overwritten only where the callee gives every byte a
 * public value. A second pointer to that same word may overwrite it again. */
NI void reset(Record *r, unsigned *out, unsigned value)
{
    r->state[5] = r->count;
    r->count = 0;
    *out = value;
}

NI void reset_and_read(Record *r, unsigned *out, unsigned value)
{
    reset(r, out, value);
    observed[r->count & 7] = 1;
}

void public_reset(const byte *key)
{
    record.count = *key;
    reset_and_read(&record, &record.count, 0);
}

void secret_alias(const byte *key)
{
    record.count = *key;
    reset_and_read(&record, &record.count, *key);
}

/* The initializer writes secrets both to a static scratch pad and
 * through its parameter. Its caller passes a separate global record.
 * The count used in a subsequent pointer calculation stays public. */
NI void prepare(Record *r, const byte *key)
{
    for (unsigned i = 0; i < 8; i++)
        scratch[i] = key[i] ^ 0x36;
    r->state[0] = *key;
    r->count = 0;
}

NI void prepare_wrapper(Record *r, const byte *key)
{
    prepare(r, key);
}

NI void finish(Record *r)
{
    unsigned used = r->count & 63;
    clear(r->data + used, 64 - used);
}

void run_static(const byte *key)
{
    prepare_wrapper(&record, key);
    finish(&record);
}

void read_pad(const byte *key)
{
    prepare_wrapper(&record, key);
    observed[scratch[4] & 7] = 1;
}

void read_state(const byte *key)
{
    prepare_wrapper(&record, key);
    observed[record.state[0] & 7] = 1;
}

void read_alias(const byte *key, const byte *p)
{
    prepare_wrapper(&record, key);
    observed[*p & 7] = 1;
}

/* A public pointer can still deliver secret bytes. A check with public
 * argument values must keep those bytes secret. */
NI void inspect(const byte *p)
{
    observed[*p & 7] = 1;
}

void pass_address(const byte *key)
{
    inspect(scratch + (*key & 7));
}

void pass_bytes(const byte *key)
{
    inspect(key);
}

void mixed(byte *key, unsigned choose)
{
    if (choose)
        clear(scratch + (*key & 7), 16);
    else
        clear(key, 16);
}

/* Distinct calls of update within a single caller must still be
 * checked together. The count is secret on the second path. */
void mixed_fields(const byte *key, unsigned choose)
{
    if (choose) {
        record.state[0] = *key;
        update(&record);
    } else {
        record.count = *key;
        update(&record);
    }
}

/* Even when *r is secret on entry, writing the count gives the next
 * helper a public count. Its other fields still hold secrets. */
void reset_count(Record *r, unsigned count)
{
    r->count = count;
    update(r);
}

void reset_and_finish(Record *r, unsigned count)
{
    r->count = count;
    finish(r);
}

void reset_destination(Record *r)
{
    r->dest = scratch;
    init(r);
}

void overwrite_count(Record *r, unsigned count)
{
    r->count = count;
    ((byte *)&r->count)[0] = (byte)r->state[0];
    update(r);
}

void maybe_overwrite_count(Record *r, unsigned count, unsigned *out)
{
    r->count = count;
    *out = r->state[0];
    update(r);
}

void omit_count(Record *r, unsigned count, unsigned reset_it)
{
    if (reset_it)
        r->count = count;
    update(r);
}

NI void observe_state(Record *r)
{
    observed[r->state[1] & 7] = 1;
}

void reset_then_read_state(Record *r, unsigned count)
{
    r->count = count;
    observe_state(r);
}

/* An initializer stores secret state and a public count through the
 * same marked pointer. The count is public when it returns. */
NI void initialize_marked(Record *r)
{
    r->state[0] = r->state[1];
    r->count = 0;
}

void initialize_and_finish(Record *r)
{
    initialize_marked(r);
    finish(r);
}

void initialize_and_read(Record *r)
{
    initialize_marked(r);
    observed[r->count & 7] = 1;
}

NI void initialize_alias(Record *r, unsigned *out)
{
    r->count = 0;
    *out = r->state[1];
}

void reread_alias(Record *r)
{
    initialize_alias(r, &r->count);
    observed[r->count & 7] = 1;
}

NI void overwrite(Record *r)
{
    r->count = r->state[1];
}

void reread_after_call(Record *r)
{
    initialize_marked(r);
    overwrite(r);
    observed[r->count & 7] = 1;
}
