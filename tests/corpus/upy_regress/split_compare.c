int memcmp(const void *a0, const void *b0, unsigned n) {
    const unsigned char *a = a0, *b = b0;
    while (n--) {
        unsigned x = *a++, y = *b++;
        if (x < y) return -1;
        if (x > y) return 1;
    }
    return 0;
}
