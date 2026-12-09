/* Callers of the word-at-a-time __aeabi_memclr4 and __aeabi_memcpy4 of words.S (#134), which
 * are proved only for word-aligned blocks: a caller is proved where its blocks are proved
 * aligned (an object of the program, a pointer the source accesses an int through), and
 * not where nothing says they are (a parameter it only passes on, an address one byte
 * into an object).  MUTANT 1: clear_g passes its object from its second byte. */
typedef unsigned int size_t;
void __aeabi_memclr4(void *dest, size_t n);
void __aeabi_memcpy4(void *dest, const void *src, size_t n);

struct s { int a[5]; };
struct s g, h;

void clear_g(void) {
#if MUTANT == 1
    __aeabi_memclr4((char *)&g + 2, 8);
#else
    __aeabi_memclr4(&g, sizeof g);
#endif
}

void copy_g(void) { __aeabi_memcpy4(&g, &h, sizeof g); }

/* The store through p promises it int-aligned (C11 6.3.2.3p7). */
void clear_used(struct s *p) {
    p->a[0] = 1;
    __aeabi_memclr4(p, sizeof *p);
}

/* Nothing promises p aligned: a pointer converted from an integer need not be. */
void clear_param(struct s *p) { __aeabi_memclr4(p, sizeof *p); }

void clear_odd(void) { __aeabi_memclr4((char *)&g + 1, 8); }

void _start(void) { for (;;); }
