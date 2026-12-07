/* An error callback reached with a string literal (#83, libsecp256k1's ARG_CHECK): a
   function of the unit whose type is not the pointer's (calling it through the pointer is
   undefined, C11 6.5.2.2p9) and one that writes into the literal (undefined too, 6.4.5p7)
   are no targets of the call; equal literals may sit at different copies on the two sides. */
#include <stddef.h>

typedef struct {
    void (*fn)(const char *text, void *data);
    const void *data;
} callback;
typedef struct {
    unsigned n[10];
} fe;
typedef struct {
    callback illegal;
    int count;
} context;

static void callback_call(const callback *const cb, const char *const text)
{
    cb->fn(text, (void *)cb->data);
}

/* Not of the callback's type: its second parameter points to a structure. */
void fe_get_b32(unsigned char *r, const fe *a)
{
    r[0] = a->n[9] >> 14;
    r[1] = a->n[9] >> 6;
}

/* The callback's type, writing into the text it is given. */
void scribble(const char *text, void *data)
{
    (void)data;
    ((char *)text)[0] = 1;
}

/* The callback's type: reads the text. */
void count_illegal(const char *text, void *data)
{
    *(int *)data += text[0];
}

int pubkey_parse(const context *ctx, void *pubkey, const unsigned char *input)
{
    if (pubkey == NULL) {
        callback_call(&ctx->illegal, "pubkey != NULL");
        return 0;
    }
    if (input == NULL) {
        callback_call(&ctx->illegal, "input != NULL");
        return 0;
    }
    return 1;
}

const char *other1(void) { return "xonly_pubkey != NULL"; }
const char *other2(void) { return "internal_pubkey != NULL"; }

void _start(void)
{
    for (;;) {
    }
}
