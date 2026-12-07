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

/* (clang narrows `args` to the one element read, which is another matter.) */
#ifdef GET_SEEN
int get(void) { return seen; }
#else
unsigned char get(void) { return args[0]; }
#endif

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
#endif

void _start(void) {}
