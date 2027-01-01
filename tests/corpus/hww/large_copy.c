#include <string.h>
typedef struct { unsigned char *buf; unsigned len; } Info;
void acquire(Info *);
void consume(unsigned char *, unsigned char *);
int fill(unsigned char *, unsigned char *);

void packet(void) {
    Info a = {0}, b = {0};
    acquire(&a);
    acquire(&b);
    unsigned char dst[65] = {0};
    if (a.len == 33) {
        if (!fill(dst, a.buf))
            return;
    } else {
        memcpy(dst, a.buf, 65);
    }
    consume(dst, b.buf);
}

unsigned char *lookup(unsigned char *);

void exact(void) {
    unsigned char src[65] = {0};
    unsigned char *p = lookup(src);
    if (p == src) {
        unsigned char dst[65] = {0};
        memcpy(dst, p, 65);
        consume(dst, src);
    }
}
