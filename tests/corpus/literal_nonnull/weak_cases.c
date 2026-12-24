/* An object file that refers to two undefined weak symbols, and what each of its functions
 * has to do with them (#238): the object is verified once for each way the link may leave
 * the symbols undefined, and a function that has nothing to do with the symbols a link
 * leaves undefined is the same function in that link.
 *
 * The machine code is weak_cases.S (GCC's for this file at -Os -fno-inline): the test
 * counts the results kept for each function, which depends on where the code has the
 * addresses. */
extern void first(void) __attribute__((weak));
extern void second(void) __attribute__((weak));

/* Tests one of them. */
int uses_one(int v)
{
    return first ? v + 1 : v - 1;
}

/* Tests both. */
int uses_both(int v)
{
    int r = v * 3;
    if (first)
        r += 16;
    if (!second)
        r ^= 32;
    return r;
}

/* Calls a function that tests one. */
int calls_one(int v)
{
    return uses_one(v + 5) * 2;
}

/* Calls one where the link defines it. */
void runs_one(void)
{
    if (second)
        second();
}

/* Calls through a pointer: which functions that may reach is the whole program's to say. */
int via(int (*f)(int), int v)
{
    return f(v) + 1;
}

/* These name neither. */
unsigned plain_sum(const unsigned char *p, unsigned n)
{
    unsigned h = 7;
    for (unsigned i = 0; i < n; i++)
        h = (h << 3) ^ (h >> 5) ^ p[i];
    return h;
}

int plain_max(int a, int b)
{
    return a > b ? a : b;
}

unsigned plain_mix(unsigned a, unsigned b)
{
    return plain_max(a & 0xff, b & 0xff) + (a ^ b);
}
