/* `aligned` on a typedef (issue #113): GCC documents that as part of a typedef the attribute
 * can both increase and decrease the alignment, and gives the type nothing else (clang does
 * the same).  The members, their offsets and `sizeof` are those of the structure; where an
 * object of the type is placed changes: as a member of another structure, as an element of
 * an array, `_Alignof`, the alignment an access through a pointer to it relies on.  The
 * calling convention passes an argument of the type by its natural alignment.
 *
 * Mutants build the binary from another source, which the verified source does not say:
 * 1: the typedefs without their alignment (what cverif 0.1.8 read);
 * 2: `packed` on the typedef taken as packing the structure (both compilers ignore it);
 * 3: a member more in the configuration whose keys are offsets into it. */
#include <stddef.h>
#include <stdint.h>

#if MUTANT == 1
#define TALIGN(n)
#else
#define TALIGN(n) __attribute__((aligned(n)))
#endif

typedef struct {
  uint32_t version;
  uint8_t flag;
  uint32_t delay;
} Config TALIGN(1);

struct holder {
  uint8_t tag;
  Config c;
};

/* An offset within the type, which its alignment does not change. */
uint32_t key_delay(uint32_t base) { return base | offsetof(Config, delay); }

uint32_t holder_off(void) {
  return offsetof(struct holder, c) | (sizeof(struct holder) << 8) | (_Alignof(Config) << 16) |
         (sizeof(Config) << 24);
}

uint32_t read_delay(const struct holder *h) { return h->c.delay; }

void write_delay(struct holder *h, uint32_t v) { h->c.delay = v; }

/* An array of the type: elements 12 bytes apart, aligned to one byte. */
struct many {
  uint8_t tag;
  Config c[2];
};

uint32_t many_read(const struct many *m, unsigned i) { return m->c[i & 1].flag + m->c[1].delay; }

/* Greater alignments, of a structure and of an array. */
typedef struct {
  uint32_t a;
  uint8_t b;
} Big TALIGN(8);

struct hbig {
  uint8_t t;
  Big b;
  uint8_t u;
};

uint32_t big_read(const struct hbig *p) {
  return p->u + p->b.b + (offsetof(struct hbig, u) << 8) + (sizeof(struct hbig) << 16) + (_Alignof(Big) << 24);
}

typedef uint8_t block16[16] TALIGN(4);

struct hbuf {
  uint8_t t;
  block16 b;
};

uint32_t buf_read(const struct hbuf *p, unsigned i) { return p->b[i & 15] + (offsetof(struct hbuf, b) << 8); }

/* The attribute of one declarator is not the next one's; a typedef of the typedef keeps it. */
typedef struct {
  uint32_t a;
  uint8_t b;
} One TALIGN(1), Natural;
typedef One OneAgain;

struct both {
  uint8_t t;
  OneAgain o;
  Natural n;
};

uint32_t both_layout(const struct both *p) {
  return p->o.a + p->n.a + (offsetof(struct both, n) << 8) + (sizeof(struct both) << 16);
}

/* A typedef at block scope, an object of the type on the stack whose address a callee
 * receives, and one with static storage. */
extern void use_holder(struct holder *h);

uint32_t local_holder(uint32_t v) {
  typedef struct {
    uint16_t lo;
    uint32_t hi;
  } Inner TALIGN(1);
  struct {
    uint8_t t;
    Inner i;
  } x = {1, {2, v}};
  struct holder h = {3, {4, 5, v}};
  use_holder(&h);
  return h.c.delay + x.i.hi + (offsetof(__typeof__(x), i) << 8) + (sizeof(x) << 16);
}

struct holder gholder = {7, {8, 9, 10}};

uint32_t global_holder(void) { return gholder.c.delay + gholder.c.flag; }

/* Passed by value: where its natural alignment puts it (an even register pair here). */
typedef struct {
  uint64_t a;
} Low TALIGN(1);

uint32_t pass_low(uint32_t x, Low v) { return (uint32_t)(v.a >> 16) + x; }

/* `packed` after a typedef's declarator: ignored by both compilers (with a warning). */
#if MUTANT == 2
typedef struct __attribute__((packed)) {
#else
typedef struct {
#endif
  uint8_t a;
  uint32_t b;
} Pk __attribute__((packed));

uint32_t packed_ignored(const Pk *p) { return p->b + sizeof(Pk); }

/* The shape of Trezor One / OneKey `config.c`: storage keys are offsets into a typedef that
 * is aligned to one byte, and nothing of that type is ever made. */
#define STORAGE_FIELD(TYPE, NAME) \
  uint8_t has_##NAME;             \
  TYPE NAME;
#define STORAGE_UINT32(NAME) STORAGE_FIELD(uint32_t, NAME)
#define STORAGE_BYTES(NAME, SIZE) \
  uint8_t has_##NAME;             \
  struct {                        \
    uint32_t size;                \
    uint8_t bytes[SIZE];          \
  } NAME;

typedef struct {
  STORAGE_UINT32(version)
  STORAGE_BYTES(uuid, 12)
#if MUTANT == 3
  STORAGE_UINT32(extra)
#endif
  STORAGE_UINT32(flags)
} PubConfig __attribute__((aligned(1)));

#define APP 0x0100
#define KEY_UUID (APP | offsetof(PubConfig, uuid))
#define KEY_FLAGS (APP | offsetof(PubConfig, flags))

extern int storage_get(uint16_t key, void *val, uint16_t max_len, uint16_t *len);

int config_get_flags(uint32_t *out) {
  uint16_t len = 0;
  return storage_get(KEY_FLAGS, out, sizeof(uint32_t), &len) && len == sizeof(uint32_t);
}

int config_get_uuid(uint8_t *out) {
  uint16_t len = 0;
  return storage_get(KEY_UUID, out, 12, &len) && len == 12;
}

/* Where the attribute is written decides what it applies to: after the closing brace, the
 * structure (only increased); among the specifiers, every declarator; after a declarator,
 * that one.  Two on one typedef: the greater; a typedef's own replaces its type's.  `packed`
 * on a typedef is ignored, `aligned` without a value is the target's greatest alignment. */
typedef struct {
  uint32_t a;
  uint8_t b;
} __attribute__((aligned(1))) AfterBrace;
typedef __attribute__((aligned(1))) struct {
  uint32_t a;
  uint8_t b;
} InSpecifiers;
typedef struct {
  uint32_t a;
} TwoAttrs __attribute__((aligned(1))) __attribute__((aligned(2)));
typedef struct {
  uint32_t a;
} __attribute__((aligned(2))) Replaced __attribute__((aligned(1)));
typedef struct {
  uint32_t a;
} Greatest __attribute__((aligned));
typedef struct {
  uint8_t a;
  uint32_t b;
} PackedAligned __attribute__((aligned(2), packed));
struct after_brace {
  uint8_t t;
  AfterBrace m;
};
struct in_specifiers {
  uint8_t t;
  InSpecifiers m;
};

const uint32_t layouts[] = {
    sizeof(AfterBrace),   _Alignof(AfterBrace),   offsetof(struct after_brace, m),  sizeof(struct after_brace),
    sizeof(InSpecifiers), _Alignof(InSpecifiers), offsetof(struct in_specifiers, m), sizeof(struct in_specifiers),
    _Alignof(TwoAttrs),   _Alignof(Replaced),     _Alignof(Greatest),               sizeof(PackedAligned),
    _Alignof(PackedAligned), sizeof(Pk),          _Alignof(Pk),                     _Alignof(Config[2]),
    sizeof(Config[2]),    _Alignof(block16),      sizeof(block16),                  _Alignof(struct many),
};

/* The alignment of a scalar type is not modelled: what names the typedef is refused, the rest
 * of the unit is verified. */
typedef uint32_t unaligned_u32 __attribute__((aligned(1)));
typedef uint32_t unused_u32 __attribute__((aligned(2)));

uint32_t scalar_unaligned(const void *p) { return *(const unaligned_u32 *)p; }
