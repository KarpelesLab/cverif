// A small dispatch with four loops. Each arm visits a slice of the same
// read-only table. GCC uses a moving pointer in the reverse traversal.
static const unsigned char sizes[] = { 4, 3, 2, 1, 2, 2, 3, 1 };
static const unsigned char offsets[] = { 0, 1, 3, 4, 3, 4, 3, 1 };
static const unsigned short items[] = { 3, 7, 9, 22, 35, 45, 7, 2 };
extern void send(unsigned d);

unsigned decode(const unsigned char *input, unsigned len) {
    unsigned count = 0;
    while (len) {
        unsigned code = input[--len];
        unsigned n = sizes[code & 7] & 3;
        const unsigned short *p = items + offsets[code & 7];
        switch (code & 24) {
        case 0:
            for (unsigned j = 0; j < n; j++) {
                if (p[j] != 7) send(p[j] + count);
            }
            break;
        case 8:
            for (unsigned j = 0; j < n; j++) {
                if (p[j] != 7) count += p[j];
            }
            break;
        case 16:
            for (unsigned j = n; j > 0;) {
#if MUTANT == 1
                count ^= p[--j] + 1;
#else
                count ^= p[--j];
#endif
            }
            break;
        default:
            for (unsigned j = 0; j < n; j++) {
#if MUTANT == 2
                send(p[j] + 2);
#else
                send(p[j] + 1);
#endif
            }
            break;
        }
    }
    return count;
}
