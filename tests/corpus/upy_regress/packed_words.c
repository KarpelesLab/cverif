/* Bytes with their top bit set name entries in a packed word list.
 * A word ends at the first byte with its top bit set. */
typedef unsigned char byte;
static const byte words[] = {
    'l', 'i', 'm', 'e' | 128, 'e', 'l', 'm' | 128,
    'v', 'i', 'n', 'e' | 128, 'i', 'v', 'y' | 128
};

static const byte *entry(byte index) {
    const byte *p = words;
    while (index) {
        while (*p < 128) {
            ++p;
        }
        ++p;
        --index;
    }
    return p;
}

void unpack_words(byte *out, const byte *input) {
    const byte *s = input + 1;
    unsigned mode = 0;
    while (*s) {
        if (*s >= 128) {
            if (mode) {
                *out++ = '/';
            }
            mode = 1;
            const byte *p = entry(*s & 127);
            while (*p < 128) {
                *out++ = *p++;
            }
#if MUTANT == 1
            *out++ = *p;
#else
            *out++ = *p & 127;
#endif
        } else {
            if (mode == 1) {
#if MUTANT == 2
                *out++ = '-';
#else
                *out++ = '/';
#endif
            }
            mode = 2;
            *out++ = *s;
        }
        ++s;
    }
    *out = 0;
}
