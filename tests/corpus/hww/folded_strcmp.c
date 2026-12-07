/* KeepKey's bip32_node_to_string (issue #80): a string literal passed down to a callee that
   compares it with other literals.  The source computes those comparisons itself; the binary,
   which does not inline the callee, calls strcmp on the literals. */
typedef unsigned int size_t;
typedef _Bool bool;
int strcmp(const char *, const char *);
int strncmp(const char *, const char *, size_t);

typedef struct {
  char name[21];
  bool has_contract;
} Coin;

bool isAB(const char *s) {
  if (strcmp(s, "Cosmos") == 0) return 1;
  return strcmp(s, "Ripple") == 0;
}

bool f(const Coin *coin, const unsigned *a, bool whole) {
  const char *nm = coin->has_contract ? "Ethereum" : coin->name;
  if (!whole) {
    if (!isAB(nm) && a[3] > 1) return 0;
  }
  if (strncmp(coin->name, "Ethereum", 8) == 0 || coin->has_contract) {
    if (a[3] != 0) return 0;
  }
  return 1;
}

/* The source's next call is a strcmp too, on other strings. */
bool g(const Coin *coin, const char *other, const unsigned *a) {
  const char *nm = coin->has_contract ? "Ethereum" : coin->name;
  if (!isAB(nm) && a[3] > 1) return 0;
  return strcmp(coin->name, other) == 0;
}
