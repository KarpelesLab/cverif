/* Wire protocol encode/decode: endianness helpers, packed headers, unaligned access, TLV. */
#include "rw_common.h"

static inline uint16_t get_be16(const uint8_t *p) { return (uint16_t)(p[0] << 8 | p[1]); }
static inline uint32_t get_be32(const uint8_t *p) {
    return (uint32_t)p[0] << 24 | (uint32_t)p[1] << 16 | (uint32_t)p[2] << 8 | p[3];
}
static inline uint16_t get_le16(const uint8_t *p) { return (uint16_t)(p[0] | p[1] << 8); }
static inline uint32_t get_le32(const uint8_t *p) {
    return p[0] | (uint32_t)p[1] << 8 | (uint32_t)p[2] << 16 | (uint32_t)p[3] << 24;
}
static inline void put_be16(uint8_t *p, uint16_t v) {
    p[0] = (uint8_t)(v >> 8);
    p[1] = (uint8_t)v;
}
static inline void put_be32(uint8_t *p, uint32_t v) {
    p[0] = (uint8_t)(v >> 24);
    p[1] = (uint8_t)(v >> 16);
    p[2] = (uint8_t)(v >> 8);
    p[3] = (uint8_t)v;
}
static inline void put_le16(uint8_t *p, uint16_t v) {
    p[0] = (uint8_t)v;
    p[1] = (uint8_t)(v >> 8);
}

uint16_t rd_be16(const uint8_t *p) { return get_be16(p); }
uint32_t rd_be32(const uint8_t *p) { return get_be32(p); }
uint16_t rd_le16(const uint8_t *p) { return get_le16(p); }
uint32_t rd_le32(const uint8_t *p) { return get_le32(p); }
uint64_t rd_le64(const uint8_t *p) { return get_le32(p) | (uint64_t)get_le32(p + 4) << 32; }
void wr_be16(uint8_t *p, uint16_t v) { put_be16(p, v); }
void wr_be32(uint8_t *p, uint32_t v) { put_be32(p, v); }
uint16_t swap16(uint16_t v) { return (uint16_t)(v << 8 | v >> 8); }
uint32_t htonl_(uint32_t v) { return __builtin_bswap32(v); }

/* A packed on-wire header. */
typedef struct PACKED {
    uint8_t version;
    uint16_t length;
    uint32_t sequence;
    uint8_t flags;
    uint16_t checksum;
} wire_hdr_t;
_Static_assert(sizeof(wire_hdr_t) == 10, "packed header");
_Static_assert(offsetof(wire_hdr_t, sequence) == 3, "packed offset");

typedef struct {
    uint32_t sequence;
    uint16_t length;
    uint8_t version;
    uint8_t flags;
} msg_info_t;

uint32_t hdr_sequence(const wire_hdr_t *h) { return h->sequence; }
void hdr_set_length(wire_hdr_t *h, uint16_t len) { h->length = len; }

bool hdr_parse(msg_info_t *out, const wire_hdr_t *h) {
    if (h->version != 2)
        return false;
    out->version = h->version;
    out->length = h->length;
    out->sequence = h->sequence;
    out->flags = h->flags;
    return true;
}

void hdr_build(wire_hdr_t *h, const msg_info_t *in) {
    h->version = 2;
    h->length = in->length;
    h->sequence = in->sequence;
    h->flags = in->flags;
    h->checksum = (uint16_t)(in->length ^ (in->sequence & 0xffff) ^ (in->sequence >> 16));
}

/* The same header parsed byte-wise in network order. */
bool hdr_parse_be(msg_info_t *out, const uint8_t raw[10]) {
    if (raw[0] != 2)
        return false;
    out->version = raw[0];
    out->length = get_be16(raw + 1);
    out->sequence = get_be32(raw + 3);
    out->flags = raw[7];
    return get_be16(raw + 8) == (uint16_t)(out->length ^ (out->sequence & 0xffff) ^ (out->sequence >> 16));
}

unsigned hdr_serialize_be(uint8_t raw[10], const msg_info_t *in) {
    raw[0] = 2;
    put_be16(raw + 1, in->length);
    put_be32(raw + 3, in->sequence);
    raw[7] = in->flags;
    put_be16(raw + 8, (uint16_t)(in->length ^ (in->sequence & 0xffff) ^ (in->sequence >> 16)));
    return 10;
}

/* Unaligned load through a packed wrapper, the portable idiom. */
typedef struct PACKED {
    uint32_t v;
} unaligned_u32;
uint32_t load_unaligned32(const void *p) { return ((const unaligned_u32 *)p)->v; }
void store_unaligned32(void *p, uint32_t v) { ((unaligned_u32 *)p)->v = v; }

/* Type punning through a union. */
typedef union {
    uint32_t u32;
    uint16_t u16[2];
    uint8_t u8[4];
} word_t;
uint16_t high_half(uint32_t v) {
    word_t w = {.u32 = v};
    return w.u16[1];
}
uint32_t from_bytes(uint8_t b0, uint8_t b1, uint8_t b2, uint8_t b3) {
    word_t w;
    w.u8[0] = b0;
    w.u8[1] = b1;
    w.u8[2] = b2;
    w.u8[3] = b3;
    return w.u32;
}

/* Variable-length quantity: 7 bits per byte, at most 3 bytes. */
unsigned vlq_encode(uint8_t out[3], uint32_t v) {
    v &= 0x1fffff;
    unsigned n = 0;
    if (v >= 0x4000)
        out[n++] = (uint8_t)(0x80 | (v >> 14));
    if (v >= 0x80)
        out[n++] = (uint8_t)(0x80 | ((v >> 7) & 0x7f));
    out[n++] = (uint8_t)(v & 0x7f);
    return n;
}

int vlq_decode(const uint8_t in[3], uint32_t *out) {
    uint32_t v = 0;
    for (int i = 0; i < 3; i++) {
        v = (v << 7) | (in[i] & 0x7f);
        if (!(in[i] & 0x80)) {
            *out = v;
            return i + 1;
        }
    }
    return -1;
}

/* TLV with a flexible array member. */
typedef struct {
    uint8_t type;
    uint8_t len;
    uint8_t value[];
} tlv_t;
_Static_assert(sizeof(tlv_t) == 2, "flexible array member adds no size");

const tlv_t *tlv_next(const tlv_t *t) { return (const tlv_t *)(t->value + t->len); }
int tlv_first_byte(const tlv_t *t) { return t->len ? t->value[0] : -1; }
uint16_t tlv_u16(const tlv_t *t) { return t->len >= 2 ? get_le16(t->value) : 0; }
void tlv_write_u16(tlv_t *t, uint8_t type, uint16_t v) {
    t->type = type;
    t->len = 2;
    put_le16(t->value, v);
}

/* CAN-style identifier packing. */
typedef struct {
    uint32_t id : 11;
    uint32_t rtr : 1;
    uint32_t dlc : 4;
    uint32_t priority : 3;
} can_meta_t;

uint32_t can_pack(unsigned id, unsigned dlc, bool rtr) {
    can_meta_t m = {.id = id, .rtr = rtr, .dlc = dlc > 8 ? 8 : dlc, .priority = 0};
    union {
        can_meta_t m;
        uint32_t raw;
    } u = {.m = m};
    return u.raw & 0x7ffff;
}

/* Anonymous struct/union members. */
typedef struct {
    uint8_t kind;
    union {
        struct {
            uint8_t x, y;
        };
        uint16_t xy;
    };
} point_msg_t;
uint16_t point_xy(const point_msg_t *p) { return p->kind == 1 ? p->xy : (uint16_t)(p->x + p->y); }
