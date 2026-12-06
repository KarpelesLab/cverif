/* Loops whose relation needs a value the path explored read from constant data, and loops of
   a callee the binary has inline: each function is modelled on one of MicroPython's.  Each
   MUTANT changes one function of the binary. */
#include <stddef.h>
#include <stdint.h>

typedef unsigned char byte;

/* Words delimited by the high bit of their last character, each of three characters or more. */
static const char *words = "argumen\xf4" "objec\xf4" "can'\xf4" "supporte\xe4" "functio\xee" "typ\xe5";

/* find_uncompressed_string: the n'th word. */
static const byte *find_word(uint8_t n) {
    const byte *c = (const byte *)words;
    while (n > 0) {
        while ((*c & 0x80) == 0) {
            ++c;
        }
        ++c;
#if MUTANT == 1
        n -= 2;
#else
        --n;
#endif
    }
    return c;
}

/* mp_decompress_rom_string: words and characters, with spaces between them.  clang copies
   the word with a loop whose register holds the character the source reads through `word`
   from the constant table: on the path explored, the same constant on both sides at each
   arrival, and another one at the next. */
void decompress(byte *dst, const char *src_chr) {
    const byte *src = (const byte *)src_chr + 1;
    int state = 0;
    while (*src) {
        if ((byte)*src >= 128) {
#if MUTANT == 2
            if (state == 2) {
#else
            if (state != 0) {
#endif
                *dst++ = ' ';
            }
            state = 1;
            const byte *word = find_word(*src & 0x7f);
            while ((*word & 0x80) == 0) {
#if MUTANT == 3
                *dst++ = *word++ + 1;
#else
                *dst++ = *word++;
#endif
            }
#if MUTANT == 4
            *dst++ = *word;
#else
            *dst++ = (*word & 0x7f);
#endif
        } else {
            if (state == 1) {
                *dst++ = ' ';
            }
#if MUTANT == 5
            state = 1;
#else
            state = 2;
#endif
            *dst++ = *src;
        }
        ++src;
    }
    *dst = 0;
}
