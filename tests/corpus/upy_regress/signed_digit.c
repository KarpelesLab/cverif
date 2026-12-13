/* Decode a signed variable-length operand as in the bytecode interpreter. */
unsigned decode(const unsigned char *p) {
    unsigned x = 0;
    if (*p & 0x40) {
        x--;
    }
    do {
#if MUTANT == 1
        x = x << 8 | (*p & 0x7f);
#else
        x = x << 7 | (*p & 0x7f);
#endif
    } while (*p++ & 0x80);
    return x;
}
