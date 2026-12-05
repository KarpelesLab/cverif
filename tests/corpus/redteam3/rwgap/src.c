/* A store through a pointer may land in a modifiable global: in an object file the global's
 * section can lie between two read-only ones, and the gap between those is not constants. */
typedef unsigned int u32;

u32 counter;
static const unsigned char tab[8] = {1, 2, 3, 4, 5, 6, 7, 8};

u32 bump(u32 *p, u32 i) {
    *p = 7;
    return counter + tab[i & 7];
}

u32 control(u32 *p, u32 i) {
    *p = 7;
    return counter + tab[i & 7];
}
