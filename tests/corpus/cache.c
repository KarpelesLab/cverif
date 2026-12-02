/* Corpus for the proof cache: what a change invalidates.  The macros stand for edits. */
typedef unsigned int u32;

#ifndef BK
#define BK 5
#endif
#ifndef TV
#define TV 3
#endif
#ifndef AK
#define AK 7
#endif

static const u32 table[4] = {1, 2, TV, 4};

/* A helper the compiler must not inline: its callers call it. */
#ifdef HSIG
__attribute__((noinline)) u32 helper(u32 x, u32 y) { return x * 3 + y; }
#define HELPER(x) helper(x, 0)
#else
__attribute__((noinline)) u32 helper(u32 x) { return x * 3; }
#define HELPER(x) helper(x)
#endif

/* Uses the table and the helper. */
u32 uses_both(u32 i) { return table[i & 3] + HELPER(i) + AK; }

/* Uses neither. */
u32 alone(u32 x) { return (x ^ BK) + 1; }

/* Uses only the helper. */
u32 uses_helper(u32 x) { return HELPER(x) - 1; }
