/* Initialisers and copies that GCC makes calls of, or not: a large local cleared with
   `= {0}` (Trezor One's u2fhid_read_start), one copied from a constant template (OneKey's
   send_msg_features_simple), and a short copy that GCC calls at -Os where unaligned
   accesses are not allowed and expands elsewhere (Trezor Safe 7's ble_write).  Built with
   -DMUTANT=n, the binary of function n initialises or copies something else; the source
   stays as below. */
typedef unsigned int size_t;
typedef unsigned char uint8_t;
typedef unsigned short uint16_t;
typedef unsigned int uint32_t;
void *memcpy(void *, const void *, size_t);
void *memset(void *, int, size_t);
void explicit_bzero(void *, size_t);
void consume(void *p, size_t n);
int fill(void *p);
int nrf_send(const uint8_t *p, size_t n);

typedef struct {
  uint8_t buf[7600];
  uint32_t len;
  uint32_t pos;
} ReadBuffer;

/* 1: the binary clears all but the last word. */
int read_start(int x) {
#if MUTANT == 1
  ReadBuffer rb;
  memset(&rb, 0, sizeof(rb) - 4);
#else
  ReadBuffer rb = {0};
#endif
  rb.len = x;
  int r = fill(&rb);
  explicit_bzero(&rb, sizeof(rb));
  return r;
}

typedef struct {
  uint32_t has_vendor;
  char vendor[33];
  uint32_t major, minor, patch;
  char label[1100];
  uint8_t flags[20];
} Features;
#if MUTANT == 2
#define Features_init_default {0, "trezor.io", 1, 2, 3, "", {1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,21}}
#else
#define Features_init_default {0, "trezor.io", 1, 2, 3, "", {1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20}}
#endif

/* 2: the template differs in its last byte. */
void send_features(int major) {
  Features msg = Features_init_default;
  msg.major = major;
  consume(&msg, sizeof(msg));
}

typedef struct {
  uint8_t type;
  uint8_t addr[6];
} Addr;
typedef struct {
  int connected;
  Addr connected_addr;
} Drv;
Drv g_drv;
#define MIN(a, b) ((a) < (b) ? (a) : (b))

/* 3: the binary copies the address from one byte early; 4: one byte short. */
int ble_write(const uint8_t *data, uint16_t len) {
  Drv *drv = &g_drv;
  if (!drv->connected) return 0;
  uint8_t tx_buf[251];
  tx_buf[0] = drv->connected_addr.type;
#if MUTANT == 3
  memcpy(&tx_buf[1], &drv->connected_addr.type, sizeof(drv->connected_addr.addr));
#elif MUTANT == 4
  memcpy(&tx_buf[1], drv->connected_addr.addr, sizeof(drv->connected_addr.addr) - 1);
  tx_buf[6] = 0;
#else
  memcpy(&tx_buf[1], drv->connected_addr.addr, sizeof(drv->connected_addr.addr));
#endif
  memcpy(&tx_buf[7], data, MIN(len, 244));
  return nrf_send(tx_buf, len + 7);
}
