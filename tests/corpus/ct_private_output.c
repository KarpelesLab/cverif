/* A helper writes a secret into a caller's temporary before checking an
 * unrelated control word. Only the temporary is private to that call. */
#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

typedef struct { unsigned word; } Record;
volatile unsigned sink;
unsigned global;

NI void fill(const Record *key, Record *out)
{
    out->word = key->word;
}

NI void check_word(Record *ctrl)
{
    if (ctrl->word) sink = 1;
}

NI void stage(const Record *key, Record *out, Record *ctrl)
{
    if (out) fill(key, out);
    check_word(ctrl);
}

void private_call(const Record *key, Record *ctrl)
{
    Record tmp;
    stage(key, &tmp, ctrl);
}

void after_clear(const Record *key, Record *ctrl)
{
    Record tmp;
    global = 0;
    stage(key, &tmp, ctrl);
}

void no_output(const Record *key, Record *ctrl)
{
    global = 1;
    stage(key, 0, ctrl);
}

void later_read(const Record *key, Record *ctrl)
{
    Record tmp;
    stage(key, &tmp, ctrl);
    if (tmp.word) sink = 1;
}

void alias_call(const Record *key)
{
    Record tmp;
    stage(key, &tmp, &tmp);
}

void external_output(const Record *key, Record *out, Record *ctrl)
{
    stage(key, out, ctrl);
}

Record *saved;

NI void publish(const Record *key, Record *out)
{
    saved = out;
    fill(key, out);
    check_word(saved);
}

void retained_output(const Record *key)
{
    Record tmp;
    publish(key, &tmp);
    saved = 0;
}

NI void with_flags(const Record *r, unsigned flags)
{
    if (global == flags) sink = r->word;
}

void flag_call(const Record *key)
{
    Record tmp = {key->word};
    with_flags(&tmp, 2);
}

/* Bits of the temporary's address can select a completely different
 * object. The write through ctrl must still reach check_word. */
NI void mixed(const Record *key, Record *out, Record *ctrl)
{
    fill(key, ctrl + (((unsigned)out >> 4) & 1));
    check_word(ctrl);
}

void mixed_address(const Record *key, Record *ctrl)
{
    Record tmp;
    mixed(key, &tmp, ctrl);
}

NI void relay(const Record *key, Record *out, Record *ctrl)
{
    stage(key, out, ctrl);
}

void through_relay(const Record *key, Record *ctrl)
{
    Record tmp;
    relay(key, &tmp, ctrl);
}

NI void reuse(const Record *key, Record *out)
{
    fill(key, out);
    check_word(out);
}

void reused_output(const Record *key)
{
    Record tmp;
    reuse(key, &tmp);
}

NI void alias_both(const Record *key, Record *out)
{
    stage(key, out, out);
}

void relay_alias(const Record *key)
{
    Record tmp;
    alias_both(key, &tmp);
}
