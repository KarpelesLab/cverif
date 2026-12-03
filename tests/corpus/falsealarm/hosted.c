/* Library calls a compiler of a hosted program replaces by code of its own or by another
 * library call.  Built without -ffreestanding. */
typedef unsigned char u8;
int isdigit(int);
int isascii(int);
int abs(int);
int memcmp(const void *, const void *, unsigned);
char *strchr(const char *, int);
void *memchr(const void *, int, unsigned);
extern int ext_i(int);
u8 g_arr[16];
u8 g_u8;
static const char str_c[] = "hello\xff";
static const u8 tab_u8[8] = {1, 200, 3, 4, 250, 6, 7, 128};

int digit(u8 x) {
#if MUTANT == 1
    return (unsigned)(x - '0') < 9;
#else
    return isdigit(x);
#endif
}
int digit_test(int x) {
    if (isdigit(x))
        return 3;
    return 4;
}
int ascii(int x) { return isascii(x) ? x : -1; }
int one_byte(u8 x) {
    u8 t = x;
#if MUTANT == 2
    return t - g_arr[1];
#else
    return memcmp(&t, g_arr, 1);
#endif
}
int in_string(u8 x) {
#if MUTANT == 3
    return memchr(str_c, x, 5) != 0;
#else
    return strchr(str_c, x) != 0;
#endif
}
int in_string_known(void) { return strchr(str_c, tab_u8[4]) != 0; }
int in_string_found(void) {
#if MUTANT == 4
    return strchr(str_c, 'z') != 0;
#else
    return strchr(str_c, 'l') != 0;
#endif
}
int either(void) { return (g_u8 ? ext_i : abs)(3); }
