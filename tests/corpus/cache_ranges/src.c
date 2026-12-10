/* A static written by name only: what every store leaves in it holds at the entry of every
   function (`static_ranges`), f's proof rests on it, and it comes from set_mode, which is not
   part of f's closure.  With HI=3, mode may be 3 and f's binary (bin.c) is wrong. */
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
    return mode >= 2;
}

int get_mode(void)
{
    return mode;
}
