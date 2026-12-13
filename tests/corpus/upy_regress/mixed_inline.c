extern void emit(unsigned);
extern void special(unsigned);
__attribute__((noinline)) void item(unsigned x) {
    if (x & 1) {
        special(x >> 1);
    } else {
        if (x & 2) emit(2);
        if (x & 4) emit(4);
        if (x & 8) emit(8);
        if (x & 16) emit(16);
    }
}
void scan(unsigned a, unsigned b, unsigned c, unsigned d) {
    item(a);
    item(b);
    item(c);
    if (d & 1) {
#if EXPANDED == 2
        special(d >> 2);
#elif EXPANDED
        special(d >> 1);
#else
        item(d);
#endif
    }
}
