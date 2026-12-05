/* `bump` reads the global before the store, which is wrong where `p` points to it. */
typedef unsigned int u32;

u32 counter;
static const unsigned char tab[8] = {1, 2, 3, 4, 5, 6, 7, 8};

u32 bump(u32 *p, u32 i) {
    u32 c = counter;
    *p = 7;
    return c + tab[i & 7];
}

u32 control(u32 *p, u32 i) {
    *p = 7;
    return counter + tab[i & 7];
}
