#ifndef CHANGE
#define CHANGE 0
#endif

extern unsigned take(unsigned);
extern unsigned check(unsigned);
extern unsigned finish(unsigned);
extern unsigned plain(unsigned);
extern void send(unsigned);

static inline __attribute__((always_inline)) unsigned valid(unsigned v) {
    return v && check(v);
}

// Each bit can be clear, set and accepted, or set and rejected.
#define ADD(i) acc += !!((x & (1U << (i))) && check((i) + (CHANGE == 1)))

void records(unsigned count) {
    while (count--) {
        if (!check(count)) return;
        if (!check(count + 1)) return;
        if (!check(count + 2)) return;
        if (!check(count + 3)) return;

        unsigned result;
        if (count & 1) {
            unsigned x = take(count);
            unsigned acc = 0;
            if (valid(x)) {
                acc++;
            }
            ADD(0);
            ADD(1);
            ADD(2);
            ADD(3);
            ADD(4);
            result = finish(acc);
        } else {
            result = plain(count);
        }
        if (result) {
            send(result + (CHANGE == 2));
        }
    }
}
