/* Two variable-length fields followed by one name and one entry per
 * argument. GCC keeps the bound and line table positions in registers. */
extern const unsigned char *skip_one(const unsigned char *);
extern unsigned block_name(const unsigned char *);
extern void ext_traceback(const unsigned char *, unsigned, unsigned, const unsigned char *);

void skip_args(const unsigned char *p, const unsigned char *where) {
    unsigned char byte = *p++;
    unsigned a = byte & 3;
    unsigned k = 0;
    for (unsigned i = 0; byte & 0x80; ++i) {
        byte = *p++;
        a |= (byte & 4) << i;
        k |= ((byte & 8) >> 3) << i;
    }
    unsigned info = 0;
    unsigned cells = 0;
    for (unsigned i = 0;; ++i) {
        byte = *p++;
        cells |= (byte & 1) << i;
        info |= ((byte & 0x7e) >> 1) << (6 * i);
        if (!(byte & 0x80)) {
            break;
        }
    }
    const unsigned char *top = p + info;
#if MUTANT == 2
    unsigned offset = where - (top + cells + 1);
#else
    unsigned offset = where - (top + cells);
#endif
    unsigned name = block_name(p);
#if MUTANT == 1
    for (unsigned i = 0; i < 2 + a + k; ++i) {
#else
    for (unsigned i = 0; i < 1 + a + k; ++i) {
#endif
        p = skip_one(p);
    }
    ext_traceback(p, name, offset, top);
}
