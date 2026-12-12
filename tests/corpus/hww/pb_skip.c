/* nanopb's pb_skip_field (Trezor Safe 3 bootloader), pb_skip_varint inline: a loop that
 * hands a uint8_t local to a callee that fills it, the binary keeping the byte in a word of
 * its frame and returning the callee's `true` still in r0.  The mutants change the byte
 * read, the value returned, or leave the loop after 100000 rounds. */
#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>
typedef struct pb_istream_s pb_istream_t;
bool pb_read(pb_istream_t *stream, uint8_t *buf, size_t count);
bool pb_decode_varint32(pb_istream_t *stream, uint32_t *dest);

static bool pb_skip_varint(pb_istream_t *stream)
{
    uint8_t byte;
#if MUTANT == 3
    unsigned n = 0;
#endif
    do
    {
        if (!pb_read(stream, &byte, 1))
            return false;
#if MUTANT == 1
        if (byte == 0xc3)
            byte = 0x43;
#elif MUTANT == 3
        if (++n == 100000)
            return true;
#endif
    } while (byte & 0x80);
#if MUTANT == 2
    return byte != 0x7f;
#else
    return true;
#endif
}

static bool pb_skip_string(pb_istream_t *stream)
{
    uint32_t length;
    if (!pb_decode_varint32(stream, &length))
        return false;
    return pb_read(stream, NULL, length);
}

bool pb_skip_field(pb_istream_t *stream, int wire_type)
{
    switch (wire_type)
    {
        case 0: return pb_skip_varint(stream);
        case 1: return pb_read(stream, NULL, 8);
        case 2: return pb_skip_string(stream);
        case 5: return pb_read(stream, NULL, 4);
        default: return false;
    }
}
