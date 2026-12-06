/* Statics whose address is never taken, which no pointer can reach (KeepKey's
 * tiny_msg_poll_and_buffer, Trezor One's msg_read_common): GCC keeps them in registers
 * across a memcpy into memory a pointer argument or another object designates.  And a
 * local whose address a callee was given, which a pointer argument cannot reach either
 * (KeepKey's address_to_script_pubkey).  The mutants keep a value that the copy may have
 * changed, or across a call that may change it. */
#include <stdint.h>

typedef __SIZE_TYPE__ size_t;
void *memcpy(void *, const void *, size_t);

extern void usbPoll(void);
extern void msg_process(const uint8_t *, uint32_t);
extern void reg(void *);
extern int decode(int *ver, uint8_t *raw, size_t *raw_len, const char *addr);
extern uint8_t *scratch(void);

static uint8_t msg_tiny[256];
static uint16_t msg_tiny_id = 0xffff;
static uint8_t msg_encoded[1024];
static uint16_t exposed_id;
static uint16_t other_id;

void tiny_handler(const uint8_t *m, uint16_t id)
{
    memcpy(msg_tiny, m, sizeof(msg_tiny));
    msg_tiny_id = id;
}

int tiny_msg_poll_and_buffer(int block, uint8_t *buf)
{
    msg_tiny_id = 0xffff;
    while (msg_tiny_id == 0xffff) {
        usbPoll();
        if (!block)
            break;
    }
    if (msg_tiny_id != 0xffff)
        memcpy(buf, msg_tiny, sizeof(msg_tiny));
    return msg_tiny_id;
}

void msg_read_common(const uint8_t *buf, uint32_t len)
{
    static uint32_t msg_pos = 0;
    static uint32_t msg_encoded_size = 0;
    if (buf[0] == '#') {
        msg_encoded_size = buf[1] * 16;
        msg_pos = 0;
        return;
    }
    if (len > sizeof(msg_encoded) - msg_pos)
        len = sizeof(msg_encoded) - msg_pos;
    memcpy(msg_encoded + msg_pos, buf, len);
    msg_pos += len;
    if (msg_pos >= msg_encoded_size) {
        msg_process(msg_encoded, msg_encoded_size);
        msg_pos = 0;
    }
}

/* The source hands out the address of exposed_id; mutant 1's binary hands out another
 * static's and keeps exposed_id across the copy. */
void expose(void)
{
#if MUTANT == 1
    reg(&other_id);
#else
    reg(&exposed_id);
#endif
}

int poll_exposed(uint8_t *buf, size_t n)
{
    exposed_id = 0;
    usbPoll();
    if (exposed_id != 0)
        memcpy(buf, msg_tiny, n);
    return exposed_id;
}

/* The same with a static whose address is never taken: kept across the copy, but not
 * across a call of another unit, which may call set_other: mutant 3 keeps it there too. */
void set_other(uint16_t v)
{
    other_id = v;
}

int poll_sealed(uint8_t *buf, size_t n)
{
    other_id = 0;
#if MUTANT != 3
    usbPoll();
#endif
    if (other_id != 0)
        memcpy(buf, msg_tiny, n);
#if MUTANT == 3
    usbPoll();
#endif
    return other_id;
}

int script(const char *addr, uint8_t *spk, size_t *spk_len)
{
    uint8_t raw[40];
    size_t raw_len = 0;
    int ver = 0;
    if (!decode(&ver, raw, &raw_len, addr))
        return 0;
    spk[0] = ver ? ver + 0x50 : 0;
    spk[1] = raw_len;
    memcpy(spk + 2, raw, raw_len);
    *spk_len = raw_len + 2;
    return 1;
}

/* A destination obtained after the local's address was handed out may point into it:
 * mutant 2 keeps the length across the copy. */
size_t copied(const char *addr, const uint8_t *src)
{
    uint8_t raw[40];
    size_t raw_len = 0;
    int ver = 0;
    decode(&ver, raw, &raw_len, addr);
    uint8_t *d = scratch();
#if MUTANT == 2
    size_t kept = raw_len;
    memcpy(d, src, 64);
    return kept;
#else
    memcpy(d, src, 64);
    return raw_len;
#endif
}
