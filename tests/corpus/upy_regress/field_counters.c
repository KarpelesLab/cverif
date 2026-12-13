/* GCC carries both output fields in registers. The first iteration only
 * changes one of them. */
struct tally {
    unsigned set;
    unsigned clear;
};

void tally(struct tally *out, const unsigned char *data, unsigned n) {
    out->set = 0;
    out->clear = 0;
    for (unsigned i = 0; i < n; ++i) {
        if (data[i]) {
            ++out->set;
        } else {
#if MUTANT
            out->clear += 2;
#else
            ++out->clear;
#endif
        }
    }
    out->set *= 4;
    out->clear *= 4;
}
