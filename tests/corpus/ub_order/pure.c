/* A call of a pure function of the C library (a hosted program's strlen, which writes
 * nothing and returns) is no point where the program may stop (see tests/ub_order.rs): what
 * the source must not do after it holds from the last such point before it. */

typedef unsigned int size_t;
size_t strlen(const char *);
extern void stop(void);

/* An int access after a call that may stop, then strlen: aligned only once stop returned. */
int stop_then_strlen(int *p, const char *s) {
    stop();
    (void)strlen(s);
    return *p;
}

/* An int access after strlen alone: aligned wherever the source is defined. */
int strlen_then_load(int *p, const char *s) {
    (void)strlen(s);
    return *p;
}
