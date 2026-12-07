/* A pure library call the source makes at every round of a loop, which the binary makes once
   before the loop and keeps in a register (GitHub issue #76's own reproduction, KeepKey's
   pin_request): the loop of check() stores nothing, so GCC computes strlen(p->pin) once.
   Built with -DMUTANT=n, the binary does something else; the source stays as below:
     1: count() computes its bound once, before a loop that writes a null character into the
        string (a stale length);
     2: scan() computes its bound once, before a loop that calls a function that may change
        the string;
     3: the bound of check()'s loop is the length of another string;
     4: the bound of check()'s loop is the length less one;
     5: clear() computes its bound once, before a loop that stores through another pointer,
        which may point into the string. */
typedef unsigned int size_t;
typedef unsigned char uint8_t;
typedef unsigned int uint32_t;
typedef int int32_t;
typedef _Bool bool;
size_t strlen(const char *);
void touch(char *);

static char matrix[10] = "XXXXXXXXX";
typedef struct {
  uint8_t a, b;
  char pin[10];
} info_t;

static bool check(info_t *p) {
  bool ret = 1;
  if (!(strlen(p->pin) >= 1 && strlen(p->pin) <= 9)) ret = 0;
#if MUTANT == 3
  for (uint8_t i = 0; i < strlen(p->pin + 1); i++) {
#elif MUTANT == 4
  size_t n = strlen(p->pin) - 1;
  for (uint8_t i = 0; i < n; i++) {
#else
  for (uint8_t i = 0; i < strlen(p->pin); i++) {
#endif
    uint8_t num = p->pin[i] - '0';
    if (num < 1 || num > 9) ret = 0;
  }
  return ret;
}

static void decode(info_t *p) {
  for (uint32_t i = 0; i < strlen(p->pin); i++) {
    int32_t j = p->pin[i] - '1';
    if (j >= 0 && (uint32_t)j < strlen(matrix))
      p->pin[i] = matrix[j];
    else
      p->pin[i] = 'X';
  }
}

bool req(info_t *p) {
  if (check(p)) {
    decode(p);
    return 1;
  }
  return 0;
}

/* The digits before the first comma, which the loop cuts the string at. */
int count(char *s) {
  int n = 0;
#if MUTANT == 1
  size_t len = strlen(s);
  for (size_t i = 0; i < len; i++) {
#else
  for (size_t i = 0; i < strlen(s); i++) {
#endif
    if (s[i] == ',')
      s[i] = 0;
    else
      n++;
  }
  return n;
}

/* A loop that hands the string to a function that may change it at every round. */
int scan(char *s) {
  int n = 0;
#if MUTANT == 2
  size_t len = strlen(s);
  for (size_t i = 0; i < len; i++) {
#else
  for (size_t i = 0; i < strlen(s); i++) {
#endif
    touch(s);
    n++;
  }
  return n;
}

/* A loop that stores through a pointer that may point into the string. */
int clear(char *s, char *q) {
  int n = 0;
#if MUTANT == 5
  size_t len = strlen(s);
  for (size_t i = 0; i < len; i++) {
#else
  for (size_t i = 0; i < strlen(s); i++) {
#endif
    q[i] = 0;
    n++;
  }
  return n;
}
