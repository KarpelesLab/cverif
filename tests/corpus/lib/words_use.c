/* Callers of the word-at-a-time __aeabi_memclr4 and __aeabi_memcpy4 of words.S (#134), which
 * are proved only for word-aligned blocks: a caller is proved where its blocks are proved
 * aligned (an object of the program, a pointer the source accesses an int through before the call), and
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

/* The int read through p comes only after the call: had p been misaligned, the call would
 * have trapped before the read that makes it undefined. */
int clear_then_read(void *p) {
    __aeabi_memclr4(p, 8);
    return *(int *)p;
}

/* The same, with a call that may not return in between. */
extern void stop(void);
int clear_stop_read(void *p) {
    __aeabi_memclr4(p, 8);
    stop();
    return *(int *)p;
}

void clear_odd(void) { __aeabi_memclr4((char *)&g + 1, 8); }

void _start(void) { for (;;); }
