/* src.c with f compiled as if mode were never 2 or more. */
#ifndef HI
#define HI 1
#endif

static int mode;

void set_mode(int m)
{
    mode = m ? HI : 0;
}

int f(void)
{
    (void)mode;
    return 0;
}

int get_mode(void)
{
    return mode;
}
