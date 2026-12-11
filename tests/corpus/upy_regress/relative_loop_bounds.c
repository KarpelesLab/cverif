unsigned suffix_sum(const unsigned *data, unsigned pos, unsigned stop, unsigned base) {
    unsigned sum = 0;
    for (unsigned i = pos; i < stop; ++i) {
        sum += data[base - i];
#if MUTANT
        sum += 1;
#endif
    }
    return sum;
}
