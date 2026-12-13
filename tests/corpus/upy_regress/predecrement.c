extern int part(unsigned);
extern int sep(unsigned);

const unsigned char *tail(const unsigned char *s, unsigned n) {
    for (const unsigned char *p = s + n; --p >= s;) {
        if (part(*p) || sep(*p) || *p == ':') {
            continue;
        }
#if MUTANT
        return p;
#else
        return p + 1;
#endif
    }
    return s;
}
