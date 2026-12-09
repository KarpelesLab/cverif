/* Statics the unit only stores to (issue #95): nothing can read them, and GCC removes them
   with every store to them.  Each macro makes one of them observable after all (or the
   object one the compiler keeps). */
#if defined(VOLATILE)
static volatile int command;
#elif defined(SECTION)
static int command __attribute__((section(".bss.command")));
#else
static int command;
#endif
static unsigned char args[8];
static struct {
    int a;
    char buf[6];
} st;
int seen;
int other;

void set(int c, unsigned char a)
{
    static int calls;
    calls = c;
    command = c;
    args[0] = a;
    st.a = c + 1;
    st.buf[1] = a;
    seen = a;
}

/* (clang narrows `args` to the one element read: `args.0`.) */
unsigned char get(void) { return args[0]; }

#if defined(READ)
/* Read by a function (one the compiler removes). */
static int peek(void) { return command; }
#elif defined(ADDR)
/* Its address taken (by a function the compiler removes). */
static int *where(void) { return &command; }
#elif defined(UNREAD)
/* A function of the unit the front end cannot read (which may read it). */
static int unread(int n, int m)
{
    int a[n][m];
    a[0][0] = command;
    return a[0][0];
}
#elif defined(UNREAD_ASM)
/* A function the front end cannot read that names it only in the text of its assembly (a
   comment, split over two literals). */
static inline int unread(int n, int m)
{
    int a[n][m];
    __asm__ volatile("@ comm" "and");
    a[0][0] = n;
    return a[0][0];
}
#elif defined(UNREAD_OTHER)
/* Issue #128: functions the front end cannot read (CMSIS's exclusive accesses, in every unit
   that includes the header) that do not name it: it stays unobservable. */
static inline unsigned ldrex(volatile unsigned *p)
{
    unsigned r;
    __asm__ volatile("ldrex %0, %1" : "=r"(r) : "Q"(*p));
    return r;
}
static inline void clrex(void) { __asm__ volatile("clrex" ::: "memory"); }
#endif

#if defined(NAKED_ELSEWHERE) || defined(NAKED_HERE)
/* Issue #128, Trezor's bootutils.c: a `naked` function (sysutils.c's call_with_new_stack)
   that this unit declares first, through a header's prototype, and calls.  Defined in
   another unit (write_only_naked.c), its text cannot name this unit's statics: `command`
   stays unobservable.  Defined here, it keeps every static of the unit observable. */
void stack_switch(void);
void go(void) { stack_switch(); }
#endif
#if defined(NAKED_HERE)
__attribute__((naked)) void stack_switch(void) { __asm__ volatile("bx lr"); }
#endif

void _start(void) {}
