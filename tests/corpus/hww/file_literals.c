/* Compound literals outside functions (#49, #50): unnamed objects of static storage,
 * Trezor's `OPTIGA_META_VALUE` and `scm_revision.h`.  MUTANT=1 changes the initializer of
 * the binary's copy of a literal, MUTANT=2 reads another element of one. */
typedef unsigned char uint8_t;
typedef unsigned short uint16_t;

typedef struct {
  const uint8_t *ptr;
  uint16_t len;
} optiga_metadata_item;

#define OPTIGA_ACCESS_CONDITION(ac_id, oid) \
  (const optiga_metadata_item){(const uint8_t[]){ac_id, oid >> 8, oid & 0xff}, 3}
#define OPTIGA_META_VALUE(val) (const optiga_metadata_item){(const uint8_t[]){val}, 1}

static const uint16_t OID_STRETCHED_PINS[] = {0xF1D4, 0xF1D1, 0xF1D2};
#if MUTANT == 1
static const optiga_metadata_item TYPE_AUTOREF = OPTIGA_META_VALUE(0x32);
#else
static const optiga_metadata_item TYPE_AUTOREF = OPTIGA_META_VALUE(0x31);
#endif
static const optiga_metadata_item ACCESS_FIRST =
    OPTIGA_ACCESS_CONDITION(0x23, OID_STRETCHED_PINS[0]);
const optiga_metadata_item OPTIGA_META_VERSION_DEFAULT = {(const uint8_t[]){0x00, 0x00}, 2};

/* scm_revision.h: the bound is the size of a literal (an operand of sizeof only), here
 * after a function definition as where Trezor's units include it. */
static inline unsigned twice(unsigned x) { return 2 * x; }
#define SCM_REVISION_SHORT_INIT {0x12, 0x34, 0x56, 0x78}
extern const uint8_t SCM_REVISION_SHORT[sizeof((const uint8_t[])SCM_REVISION_SHORT_INIT)];
const uint8_t SCM_REVISION_SHORT[] = SCM_REVISION_SHORT_INIT;

/* A literal inside a literal, and one the program writes through a pointer. */
struct blob {
  unsigned len;
  const uint8_t *data;
};
static const struct blob *const nested = &(const struct blob){3, (const uint8_t[]){7, 8, 9}};
static int *counter = (int[]){5, 6};

extern void use(const optiga_metadata_item *);

void meta(void) {
  use(&TYPE_AUTOREF);
  use(&ACCESS_FIRST);
  use(&OPTIGA_META_VERSION_DEFAULT);
}

unsigned first(unsigned i) {
#if MUTANT == 2
  return TYPE_AUTOREF.ptr[0] + ACCESS_FIRST.ptr[(i + 1) % 3] + ACCESS_FIRST.len;
#else
  return TYPE_AUTOREF.ptr[0] + ACCESS_FIRST.ptr[i % 3] + ACCESS_FIRST.len;
#endif
}

unsigned revision(unsigned i) {
  return i < sizeof(SCM_REVISION_SHORT) ? twice(SCM_REVISION_SHORT[i]) : 0;
}

unsigned blob_byte(unsigned i) { return i < nested->len ? nested->data[i] : 0; }

void bump(int i) { counter[i & 1]++; }

int count(int i) { return counter[i & 1]; }
