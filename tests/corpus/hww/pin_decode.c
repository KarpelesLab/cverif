/* A pure library call the source reuses over unchanged memory, which the binary makes again
   (GitHub issue #76, KeepKey's pin_request): GCC calls strlen(p->pin) again at the head of
   decode()'s loop, where the source, having read the call as the value of check()'s, goes on
   to call strlen(matrix).  Built with -DMUTANT=n, the binary does something else; the
   source stays as below:
     1: the binary computes the loop's bound once, before the stores (a stale length);
     2: the binary's loop bound is the length of another string;
     3: the binary's second call is on another string. */
typedef unsigned int size_t;
typedef unsigned char uint8_t;
typedef unsigned int uint32_t;
typedef int int32_t;
size_t strlen(const char *);

static char matrix[10] = "XXXXXXXXX";
typedef struct {
  uint8_t a, b;
  char pin[10];
} info_t;

static inline __attribute__((always_inline)) int check(info_t *p) {
  int ret = 1;
  if (!(strlen(p->pin) >= 1 && strlen(p->pin) <= 9)) ret = 0;
  if (p->pin[0] < '1' || p->pin[0] > '9') ret = 0;
  return ret;
}

static inline __attribute__((always_inline)) void decode(info_t *p) {
#if MUTANT == 1
  size_t n = strlen(p->pin);
  for (uint32_t i = 0; i < n; i++) {
#elif MUTANT == 2
  for (uint32_t i = 0; i < strlen(p->pin + 1); i++) {
#else
  for (uint32_t i = 0; i < strlen(p->pin); i++) {
#endif
    int32_t j = p->pin[i] - '1';
#if MUTANT == 3
    if (j >= 0 && (uint32_t)j < strlen(matrix + 1))
#else
    if (j >= 0 && (uint32_t)j < strlen(matrix))
#endif
      p->pin[i] = matrix[j];
    else
      p->pin[i] = 'X';
  }
}

int pin_request(info_t *p) {
  if (check(p)) {
    decode(p);
    return 1;
  }
  return 0;
}

/* The issue's own check(), whose loop reads strlen(p->pin) at every round: GCC computes it
   once, before the loop. */
static inline __attribute__((always_inline)) int check_all(info_t *p) {
  int ret = 1;
  if (!(strlen(p->pin) >= 1 && strlen(p->pin) <= 9)) ret = 0;
  for (uint8_t i = 0; i < strlen(p->pin); i++) {
    uint8_t num = p->pin[i] - '0';
    if (num < 1 || num > 9) ret = 0;
  }
  return ret;
}

int pin_request_all(info_t *p) {
  if (check_all(p)) {
    decode(p);
    return 1;
  }
  return 0;
}
