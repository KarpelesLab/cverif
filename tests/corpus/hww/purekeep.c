/* A value loaded before a call of a pure library function (strlen, strcmp, ...) and used
   after it: the compiler knows the call writes no memory (Trezor One's
   webusb_control_vendor_request with webusb_https_url, render_address_dialog with
   coin->cashaddr_prefix).  Built with -DMUTANT=n, the binary of function n keeps a value
   across something that may change it; the source stays as below. */
typedef unsigned int size_t;
typedef unsigned char uint8_t;
size_t strlen(const char *);
int strcmp(const char *, const char *);
void *memcpy(void *, const void *, size_t);
void touch(void);

static const char *https_url;
void set_url(const char *u) { https_url = u; }

struct url_desc {
  uint8_t len;
  uint8_t type;
  uint8_t scheme;
  char url[64];
};

int vendor_request(struct url_desc *d, int index) {
  if (index != 1) return 0;
  d->type = 3;
  d->scheme = 1;
  size_t n = strlen(https_url);
  if (n > 60) n = 60;
  d->len = n + 3;
  memcpy(d->url, https_url, n);
  return 1;
}

typedef struct {
  const char *name;
  const char *cashaddr_prefix;
  int flags;
} CoinInfo;

int render(const CoinInfo *coin, char *out, const char *addr) {
  const char *prefix = coin->cashaddr_prefix;
  if (prefix && strlen(addr) > strlen(coin->cashaddr_prefix)) {
    size_t k = strlen(coin->cashaddr_prefix);
    memcpy(out, addr + k + 1, 10);
    return k;
  }
  return -1;
}

int same_name(const CoinInfo *coin, const char *name) {
  const char *n = coin->name;
  if (strcmp(n, name) != 0) return 0;
  return coin->name[0];
}

/* 1: a call that may write memory lies between; the binary keeps the pointer. */
int across_call(struct url_desc *d) {
#if MUTANT == 1
  const char *u = https_url;
  size_t n = strlen(u);
  touch();
  memcpy(d->url, u, n & 31);
#else
  size_t n = strlen(https_url);
  touch();
  memcpy(d->url, https_url, n & 31);
#endif
  return n;
}

/* 2: a store through a character pointer lies between; the binary keeps the pointer. */
int across_store(const CoinInfo *coin, char *out) {
#if MUTANT == 2
  const char *p = coin->cashaddr_prefix;
  size_t k = strlen(p);
  out[0] = 'x';
  return k + p[0];
#else
  size_t k = strlen(coin->cashaddr_prefix);
  out[0] = 'x';
  return k + coin->cashaddr_prefix[0];
#endif
}

/* A local the call reads keeps its contents. */
void get(char *b);
size_t my_len(const char *s);
int local_keep(void) {
  char b[8];
  get(b);
  size_t n = strlen(b);
  return n + b[0];
}

/* 3: the program's own function lies between; the binary keeps a byte of the local. */
int local_across(void) {
  char b[8];
  get(b);
#if MUTANT == 3
  char c = b[0];
  size_t n = my_len(b);
  return n + c;
#else
  size_t n = my_len(b);
  return n + b[0];
#endif
}
