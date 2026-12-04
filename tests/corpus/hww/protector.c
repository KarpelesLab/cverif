/* Functions built with a stack protector (-fstack-protector, -strong, -all): the canary
 * the prologue copies from __stack_chk_guard is checked against the guard at every
 * return, with a call to __stack_chk_fail where they differ. */
extern void fill(char *p, int n);
extern int ext(int);
extern void sink(int);

int buffer(int x)
{
    char buf[16];
    buf[0] = (char)x;
    fill(buf, 16);
#if MUTANT == 1
    return buf[2] + x;
#else
    return buf[1] + x;
#endif
}

int calls(int x)
{
    return ext(x) + ext(x + 1);
}

int leaf(int x)
{
    return x * 3;
}

int loop(int n)
{
    int s = 0;
    for (int i = 0; i < n; i++)
        s += ext(i);
    return s;
}

int loop_buffer(int n)
{
    char buf[8];
    int s = 0;
    for (int i = 0; i < n; i++) {
        buf[0] = (char)i;
        fill(buf, 8);
        s += buf[3];
    }
    return s;
}

void two_exits(int x)
{
    if (x > 3) {
        sink(x);
        return;
    }
    char b[12];
    fill(b, x);
#if MUTANT == 2
    sink(b[1]);
#else
    sink(b[0]);
#endif
}
