/* A pair of scans or a pair of passes filling missing entries. A pass
 * can exit after one iteration, before its body is visited twice. */
unsigned scan_or_fill(unsigned *p, unsigned *q, const unsigned *r,
                      unsigned a, unsigned b, unsigned scan) {
    unsigned value = 0;
    if (scan) {
        for (unsigned i = 0; i < a; ++i) {
            value += p[i];
        }
        for (unsigned j = 0; j < b; ++j) {
            value ^= q[j];
        }
    } else {
        for (unsigned i = 0; i < a; ++i) {
            if (!p[i]) {
                p[i] = q[i];
            }
        }
        for (unsigned j = 0; j < b; ++j) {
            if (!q[j]) {
#if MUTANT
                q[j] = r[j] + 1;
#else
                q[j] = r[j];
#endif
            }
        }
    }
    return value;
}
