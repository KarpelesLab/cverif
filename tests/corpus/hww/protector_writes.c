/* Protected functions that change __stack_chk_guard themselves: their canary check fails
 * where the source returns normally. */
extern unsigned int __stack_chk_guard;
extern int ext(int);
extern unsigned int rnd(void);

int writes_then_calls(int x)
{
    __stack_chk_guard = rnd();
    return ext(x);
}

int writes_late(int x)
{
    int r = ext(x);
    __stack_chk_guard = 5;
    return r;
}

void init(void)
{
    __stack_chk_guard = rnd();
}
