struct state {
    const unsigned char *input;
    int *out;
    int buffer[2];
};

int set_and_check(struct state *s, const unsigned char *input) {
    s->input = input;
    s->out = s->buffer;
    unsigned bits = 0;
    unsigned char byte;
    do {
        byte = *s->input++;
        bits += byte & 127u;
#if MUTANT
        if (bits == 256) {
            s->out = 0;
        }
#endif
    } while (byte & 128);
    return s->out == s->buffer && bits == 7;
}
