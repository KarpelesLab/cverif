// Keep the two copies of the checkpoint call in the expanded object.
#ifdef EXPANDED
#pragma GCC optimize ("no-crossjumping")
#endif
extern int checkpoint(void *) __attribute__((returns_twice));
extern int advance(void);
extern int test(void);
extern int recover(void);

unsigned scan(void) {
    unsigned frame[8];
top:
    if (checkpoint(frame)) goto failed;
next:
    if (advance()) return 1;
    goto top;
failed:
    while (recover()) {
        if (test()) return 0;
    }
#ifdef EXPANDED
#if EXPANDED == 2
    if (checkpoint(frame)) goto next;
#else
    if (!checkpoint(frame)) goto next;
#endif
    goto failed;
#else
    goto top;
#endif
}
