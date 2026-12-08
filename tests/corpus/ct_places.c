/* A secret stored into a global at a fixed address (#114): a callee checked for the secrets
 * its caller gives it finds secrets in memory only in the words stored to, and reads every
 * other global as public (`name`, branching on the public `lang`).  The other callees read the
 * word that holds the secret, directly, through a pointer, a pointer loaded from memory, an
 * index not bounded, or one level down: they are not constant time.  A secret stored at an
 * address that depends on the secrets leaves no fixed place: all of memory is secret then. */
#include <stdint.h>

uint8_t lang = 1;
uint8_t buf[64];
uint8_t *gp = &buf[40];
static const char *const tab[4] = {"a", "b", "c", "d"};
static const uint8_t sbox[16] = {7, 3, 9, 1, 4, 8, 2, 6, 5, 0, 11, 15, 13, 10, 12, 14};

__attribute__((noinline)) const char *name(void) {
  if (lang >= 4) return "x";
  return tab[lang];
}

/* Reads the next word of buf: public (a table lookup on it). */
__attribute__((noinline)) int next(void) {
  return sbox[buf[44] & 15];
}

/* Reads the secret word: a table lookup on it. */
__attribute__((noinline)) int leak_direct(void) {
  return sbox[buf[40] & 15];
}

__attribute__((noinline)) int leak_ptr(const uint8_t *p) {
  return sbox[*p & 15];
}

__attribute__((noinline)) int leak_loaded(void) {
  return sbox[*gp & 15];
}

__attribute__((noinline)) int leak_index(unsigned i) {
  return sbox[buf[i & 63] & 15];
}

/* One level down: a callee of the callee reads the secret word, another the public one. */
__attribute__((noinline)) int mid(void) {
  return leak_direct() + (name()[0] == 'b');
}

__attribute__((noinline)) int mid_ok(void) {
  return next() + (name()[0] == 'b');
}

const char *f1(uint16_t len) { /* the issue's: the secret into buf[40] */
  buf[40] = (uint8_t)len;
  return name();
}

const char *f3(uint16_t len) { /* into a local */
  uint8_t local[8];
  volatile uint8_t *p = local;
  p[3] = (uint8_t)len;
  return name();
}

int f_next(uint16_t len) {
  buf[40] = (uint8_t)len;
  return next();
}

int f_mid_ok(uint16_t len) {
  buf[40] = (uint8_t)len;
  return mid_ok();
}

int m_direct(uint16_t len) {
  buf[40] = (uint8_t)len;
  return leak_direct();
}

int m_ptr(uint16_t len) {
  buf[40] = (uint8_t)len;
  return leak_ptr(&buf[40]);
}

int m_loaded(uint16_t len) {
  buf[40] = (uint8_t)len;
  return leak_loaded();
}

int m_index(uint16_t len, unsigned i) {
  buf[40] = (uint8_t)len;
  return leak_index(i);
}

int m_mid(uint16_t len) {
  buf[40] = (uint8_t)len;
  return mid();
}

/* The secret at an address that depends on it: no fixed place, all of memory secret. */
const char *m_secret_addr(uint16_t len) {
  buf[len & 7] = (uint8_t)len;
  return name();
}

void _start(void) {
  f1(1); f3(1); f_next(1); f_mid_ok(1); m_direct(1); m_ptr(1); m_loaded(1); m_index(1, 2);
  m_mid(1); m_secret_addr(1);
  for (;;) {}
}
