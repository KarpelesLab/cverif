/* Callers that give secrets to the word routines of words.S, which are proved only for
 * blocks aligned to 4 bytes (follow-up to #180): a copy and a wipe of a key held in words,
 * and a copy to a destination that is not aligned.  The marks are given by the test. */
typedef unsigned int size_t;
void __aeabi_memclr4(void *, size_t);
void __aeabi_memcpy4(void *, const void *, size_t);

unsigned key[8], out[9];
void copy_key(void) { __aeabi_memcpy4(out, key, sizeof key); }
void wipe_key(void) { __aeabi_memclr4(key, sizeof key); }
#ifdef ODD
void copy_key_odd(void) { __aeabi_memcpy4((char *)out + 1, key, sizeof key); }
#endif

void _start(void) { for (;;); }
