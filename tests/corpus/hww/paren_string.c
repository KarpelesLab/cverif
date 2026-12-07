/* Parenthesised string literals initialising character arrays (issue #102), as KeepKey's
   X-macros write them (`(#NAME)`, `{(CONTRACT_ADDRESS)}`): GCC and clang take them as the
   bare literals, size and zero padding included.  MUTANT changes one byte (or the size) of
   the binary's data. */

#ifndef MUTANT
#define MUTANT 0
#endif

#if MUTANT == 1
#define ABC "abd"
#else
#define ABC "abc"
#endif

#if MUTANT == 2
#define ADDR "\x01\x02\x04"
#else
#define ADDR "\x01\x02\x03"
#endif

#if MUTANT == 3
#define LONG "abcde"
#else
#define LONG "abcd"
#endif

const char bare[] = (ABC);
const char deep[8] = ((("xy")));
const char braced[] = { (ABC) };
const char trailing[] = { "abc", };
const char longer[] = (LONG);
const unsigned short wide[] = (u"ab");

typedef struct { unsigned size; unsigned char bytes[20]; } addr_t;
typedef struct { int has; addr_t a; } coin_t;
const coin_t coins[] = {
    { 1, {20, {(ADDR)}} },
    { 1, {20, (ADDR)} },
};

typedef struct {
    int has_name; char name[17];
    int has_short; char shortcut[10];
    int has_addr; addr_t contract;
    int decimals;
} token_t;
const token_t tokens[] = {
    { 1, ("Golem"), 1, ("GNT"), 1, {20, {(ADDR)}}, 18, },
    { 1, "MAYAChain", 1, ("MAYA" "X"), 0, {0}, 8, },
};

/* A literal that only starts an expression is not the array's initializer: `("ab")[1]` is
   the first element of `s`, by brace elision. */
struct elided { char s[2]; int x; };
const struct elided elided = { ("ab")[1], 'q', 5 };

int get_bare(int i) { return bare[i & 3]; }
int get_deep(int i) { return deep[i & 7]; }
int get_braced(int i) { return braced[i & 3]; }
int get_trailing(int i) { return trailing[i & 3]; }
int size_longer(void) { return sizeof longer; }
int get_wide(int i) { return wide[i % 3]; }
int get_coin(int c, int i) { return coins[c & 1].a.bytes[i & 15]; }
int get_name(int t, int i) { return tokens[t & 1].name[i & 15]; }
int get_short(int t, int i) { return tokens[t & 1].shortcut[i & 7]; }
int get_contract(int t, int i) { return tokens[t & 1].contract.bytes[i & 15]; }
int get_decimals(int t) { return tokens[t & 1].decimals; }
int get_elided(int i) { return elided.s[i & 1] + elided.x; }
