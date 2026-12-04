/* sha256_Raw of trezor-crypto's sha2.c (Trezor One builds it at -O3), reduced: Init, Update
 * and Final inlined into Raw, the compression function and memzero external.  The left-over
 * bytes are copied into the context's buffer by a memcpy whose length is below the buffer's
 * size; the compiler knows the bit count after it, which lies outside the copied range.
 * MUTANT=n builds a wrong version for the tests. */
typedef unsigned char u8;
typedef unsigned int u32;
typedef unsigned long long u64;
typedef unsigned int size_t;

void *memcpy(void *, const void *, size_t);
void *memset(void *, int, size_t);
void memzero(void *const pnt, const size_t len);
void sha256_Transform(const u32 *state_in, const u32 *data, u32 *state_out);

#define BLOCK 64
#define SHORT_BLOCK (BLOCK - 8)

typedef struct {
    u32 state[8];
    u64 bitcount;
    u32 buffer[BLOCK / sizeof(u32)];
} CTX;

static const u32 initial[8] = {0x6a09e667UL, 0xbb67ae85UL, 0x3c6ef372UL, 0xa54ff53aUL,
                               0x510e527fUL, 0x9b05688cUL, 0x1f83d9abUL, 0x5be0cd19UL};

#define REVERSE32(w, x)                                              \
    {                                                                \
        u32 tmp = (w);                                               \
        tmp = (tmp >> 16) | (tmp << 16);                             \
        (x) = ((tmp & 0xff00ff00UL) >> 8) | ((tmp & 0x00ff00ffUL) << 8); \
    }

void ctx_init(CTX *context) {
    if (context == (CTX *)0) {
        return;
    }
    memcpy(context->state, initial, 32);
    memzero(context->buffer, BLOCK);
    context->bitcount = 0;
}

void ctx_update(CTX *context, const u8 *data, size_t len) {
    unsigned int freespace = 0, usedspace = 0;
    if (len == 0) {
        return;
    }
    usedspace = (context->bitcount >> 3) % BLOCK;
    if (usedspace > 0) {
        freespace = BLOCK - usedspace;
        if (len >= freespace) {
            memcpy(((u8 *)context->buffer) + usedspace, data, freespace);
            context->bitcount += freespace << 3;
            len -= freespace;
            data += freespace;
            for (int j = 0; j < 16; j++) {
                REVERSE32(context->buffer[j], context->buffer[j]);
            }
            sha256_Transform(context->state, context->buffer, context->state);
        } else {
            memcpy(((u8 *)context->buffer) + usedspace, data, len);
            context->bitcount += len << 3;
            return;
        }
    }
    while (len >= BLOCK) {
        memcpy(context->buffer, data, BLOCK);
        for (int j = 0; j < 16; j++) {
            REVERSE32(context->buffer[j], context->buffer[j]);
        }
        sha256_Transform(context->state, context->buffer, context->state);
        context->bitcount += BLOCK << 3;
        len -= BLOCK;
        data += BLOCK;
    }
    if (len > 0) {
#if MUTANT == 1
        /* A word inside the copied range kept from before the copy. */
        u32 keep = context->buffer[1];
        memcpy(context->buffer, data, len);
        context->buffer[1] = keep;
#else
        memcpy(context->buffer, data, len);
#endif
        context->bitcount += len << 3;
    }
}

void ctx_final(CTX *context, u8 digest[32]) {
    unsigned int usedspace = 0;
    if (digest != (u8 *)0) {
        usedspace = (context->bitcount >> 3) % BLOCK;
        ((u8 *)context->buffer)[usedspace++] = 0x80;
        if (usedspace > SHORT_BLOCK) {
            memzero(((u8 *)context->buffer) + usedspace, BLOCK - usedspace);
            for (int j = 0; j < 16; j++) {
                REVERSE32(context->buffer[j], context->buffer[j]);
            }
            sha256_Transform(context->state, context->buffer, context->state);
            usedspace = 0;
        }
        memzero(((u8 *)context->buffer) + usedspace, SHORT_BLOCK - usedspace);
        for (int j = 0; j < 14; j++) {
            REVERSE32(context->buffer[j], context->buffer[j]);
        }
        context->buffer[14] = context->bitcount >> 32;
        context->buffer[15] = context->bitcount & 0xffffffff;
        sha256_Transform(context->state, context->buffer, context->state);
        for (int j = 0; j < 8; j++) {
            REVERSE32(context->state[j], context->state[j]);
        }
        memcpy(digest, context->state, 32);
    }
    memzero(context, sizeof(CTX));
    usedspace = 0;
}

void sha256_Raw(const u8 *data, size_t len, u8 digest[32]) {
    CTX context = {0};
    ctx_init(&context);
    ctx_update(&context, data, len);
    ctx_final(&context, digest);
}

/* A copy whose destination lies after the bit count (a longer one would write past the end
 * of the object), and a copy or fill whose length stays below it: the bit count is known
 * after them. */
u64 below(const u8 *data, size_t len, int c) {
    CTX context = {0};
    context.bitcount = 5;
    memcpy(context.buffer, data, len);
    if (len <= 32) {
        memset(context.state, c, len);
        memcpy(context.state, data, len);
    }
    u64 r = context.bitcount;
    memzero(&context, sizeof context);
    return r;
}

/* A copy or fill whose length may reach into the bit count: what is there after it is not
 * known (the mutants keep it). */
u64 reaching(const u8 *data, size_t len) {
    CTX context = {0};
    context.bitcount = 5;
    if (len <= 33) {
#if MUTANT == 2
        u64 keep = context.bitcount;
        memcpy(context.state, data, len);
        context.bitcount = keep;
#else
        memcpy(context.state, data, len);
#endif
    }
    u64 r = context.bitcount;
    if (len <= 40) {
#if MUTANT == 3
        u32 keep = context.buffer[0];
        memcpy(&context.bitcount, data, len);
        context.buffer[0] = keep;
#else
        memcpy(&context.bitcount, data, len);
#endif
    }
    r += context.buffer[0];
    memzero(&context, sizeof context);
    return r;
}
