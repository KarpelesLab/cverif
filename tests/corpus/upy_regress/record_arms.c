#ifndef CHANGE
#define CHANGE 0
#endif

typedef struct {
    unsigned byte;
    unsigned mode;
} Input;

extern void advance(Input *);
extern void write_payload(Input *, unsigned);
extern void write_mark(Input *, unsigned);
extern void close_record(Input *, unsigned);
extern int more(Input *);

static inline __attribute__((always_inline)) void record(Input *in) {
    unsigned marker = in->byte == '[' ? ']' : '}';
    advance(in);
    unsigned need = 1;
    if (in->mode & 1) {
        advance(in);
        need = 3;
    }
    unsigned matched = 0;
    while (in->byte && (need != 1 || in->byte != '\n') && matched < need) {
        if (in->byte == marker) {
            matched++;
            write_mark(in, marker + (CHANGE == 1));
        } else {
            matched = 0;
            if (in->byte == '@') {
                advance(in);
                if (in->byte == '\n') {
                    advance(in);
                    continue;
                }
            }
            write_payload(in, in->byte + (CHANGE == 2));
        }
        advance(in);
    }
    close_record(in, matched);
}

void scan(Input *in) {
    do {
        record(in);
    } while (more(in));
}
