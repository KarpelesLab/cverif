/* Locals the source leaves uninitialised, built with -ftrivial-auto-var-init=zero or
 * =pattern: the compiler fills them where they are declared (a variable-length array with
 * a call to memset). */
#include <stddef.h>
#include <stdint.h>

extern void fill(uint8_t *p, size_t n);
extern int use(const void *p, size_t n);

/* As trezor-crypto's b58tobin: a variable-length array. */
int vla(size_t n)
{
    uint8_t buf[n];
    fill(buf, n / 2);
    return use(buf, n);
}

int array(void)
{
    uint8_t buf[40];
    fill(buf, 10);
    return use(buf, sizeof buf);
}

int scalar(int c)
{
    int x;
    if (c)
        x = 5;
    return use(&x, sizeof x);
}

struct pair {
    char a;
    int b;
};

int partial(int c)
{
    struct pair v;
    v.a = (char)c;
    return use(&v.b, sizeof v.b);
}

int in_loop(int n)
{
    int s = 0;
    for (int i = 0; i < 3; i++) {
        int t;
        if (i == n)
            t = i;
        s += use(&t, sizeof t);
    }
    return s;
}

int kept(void)
{
    int x __attribute__((uninitialized));
    return use(&x, sizeof x);
}
