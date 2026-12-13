const unsigned char marker[] = {1, 2, 3, 4};
extern void change(void);

unsigned changed(unsigned offset) {
    const unsigned char *addr = (const unsigned char *)((unsigned)marker - offset);
    unsigned before = *addr;
    change();
#if MUTANT
    return 0;
#else
    return *addr != before;
#endif
}
