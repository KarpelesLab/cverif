/* A weak function called where its address is not null.  Built with -DDROPPED, the code
 * calls it without the test: the same bytes whether the link defines the function or not
 * (the only relocation against it is the call's), and not the source's behaviour where it
 * does not. */
extern int hook(void) __attribute__((weak));
int call(int v) {
#ifdef DROPPED
    return hook() + v;
#else
    if (hook)
        return hook() + v;
    return 77;
#endif
}
