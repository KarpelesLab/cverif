/* `#pragma GCC optimize` that names the stack protector.  GCC builds the functions declared
 * after it, up to the `pop_options` or `reset_options` that ends it, with what it names,
 * whatever the unit's options; clang ignores the pragma. */
extern void fill(char *p, int n);

#ifdef MUTANT
#define BODY(n)                                                                                    \
    {                                                                                              \
        char buf[16];                                                                              \
        buf[0] = (char)x;                                                                          \
        fill(buf, 16);                                                                             \
        return buf[(n) == MUTANT ? 2 : 1] + x;                                                     \
    }
#else
#define BODY(n)                                                                                    \
    {                                                                                              \
        char buf[16];                                                                              \
        buf[0] = (char)x;                                                                          \
        fill(buf, 16);                                                                             \
        return buf[1] + x;                                                                         \
    }
#endif

int before(int x) BODY(1)

#ifdef UNDECIDED
#if __has_attribute(cverif_no_such_attribute)
#pragma GCC optimize("no-stack-protector")
#endif
#endif
#ifdef REGION
#pragma GCC push_options
#endif
#if defined(NO_PROTECTOR)
#pragma GCC optimize("no-stack-protector")
#elif defined(PROTECTOR)
#pragma GCC optimize("stack-protector-all")
#endif

int after(int x) BODY(2)

/* Declared under the pragma, defined after it ended: the pragma's all the same. */
int declared(int x);

#ifdef REGION
#pragma GCC push_options
#pragma GCC optimize("O2", "stack-protector-all")
int nested(int x) BODY(3)
#pragma GCC pop_options

int inner_popped(int x) BODY(4)

#ifdef RESET
#pragma GCC reset_options
#else
#pragma GCC pop_options
#endif
#endif

int popped(int x) BODY(5)

int declared(int x) BODY(6)
