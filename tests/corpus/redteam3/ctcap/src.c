/* f is constant time in s (marked by the test).  It hands the secret down a chain of 32
 * helpers, the last of which stores what g makes of it behind the pointer, and then indexes
 * a table with what was stored: a violation.  Which helper stores the secret behind its
 * pointer parameter is found one level per round on the way up, after g is found to return
 * one, and the fixed point of the checks of the callees (`ct_auto`) reaches its cap of 64
 * rounds with f checked last assuming h1 stores nothing secret: the check of f that would
 * have taken what h1's last check found was not made.  bin.c is this file. */
#define NI __attribute__((noipa))

static const unsigned char tbl[16] = {7, 3, 9, 12, 0, 5, 14, 1, 8, 2, 15, 6, 11, 4, 10, 13};

NI int g(int s) { __asm__ volatile("" ::: "memory"); return s ^ 0x55; }
NI void h32(int s, int *p) { *p = g(s); __asm__ volatile("" ::: "memory"); }
NI void h31(int s, int *p) { h32(s ^ 31, p); __asm__ volatile("" ::: "memory"); }
NI void h30(int s, int *p) { h31(s ^ 30, p); __asm__ volatile("" ::: "memory"); }
NI void h29(int s, int *p) { h30(s ^ 29, p); __asm__ volatile("" ::: "memory"); }
NI void h28(int s, int *p) { h29(s ^ 28, p); __asm__ volatile("" ::: "memory"); }
NI void h27(int s, int *p) { h28(s ^ 27, p); __asm__ volatile("" ::: "memory"); }
NI void h26(int s, int *p) { h27(s ^ 26, p); __asm__ volatile("" ::: "memory"); }
NI void h25(int s, int *p) { h26(s ^ 25, p); __asm__ volatile("" ::: "memory"); }
NI void h24(int s, int *p) { h25(s ^ 24, p); __asm__ volatile("" ::: "memory"); }
NI void h23(int s, int *p) { h24(s ^ 23, p); __asm__ volatile("" ::: "memory"); }
NI void h22(int s, int *p) { h23(s ^ 22, p); __asm__ volatile("" ::: "memory"); }
NI void h21(int s, int *p) { h22(s ^ 21, p); __asm__ volatile("" ::: "memory"); }
NI void h20(int s, int *p) { h21(s ^ 20, p); __asm__ volatile("" ::: "memory"); }
NI void h19(int s, int *p) { h20(s ^ 19, p); __asm__ volatile("" ::: "memory"); }
NI void h18(int s, int *p) { h19(s ^ 18, p); __asm__ volatile("" ::: "memory"); }
NI void h17(int s, int *p) { h18(s ^ 17, p); __asm__ volatile("" ::: "memory"); }
NI void h16(int s, int *p) { h17(s ^ 16, p); __asm__ volatile("" ::: "memory"); }
NI void h15(int s, int *p) { h16(s ^ 15, p); __asm__ volatile("" ::: "memory"); }
NI void h14(int s, int *p) { h15(s ^ 14, p); __asm__ volatile("" ::: "memory"); }
NI void h13(int s, int *p) { h14(s ^ 13, p); __asm__ volatile("" ::: "memory"); }
NI void h12(int s, int *p) { h13(s ^ 12, p); __asm__ volatile("" ::: "memory"); }
NI void h11(int s, int *p) { h12(s ^ 11, p); __asm__ volatile("" ::: "memory"); }
NI void h10(int s, int *p) { h11(s ^ 10, p); __asm__ volatile("" ::: "memory"); }
NI void h9(int s, int *p) { h10(s ^ 9, p); __asm__ volatile("" ::: "memory"); }
NI void h8(int s, int *p) { h9(s ^ 8, p); __asm__ volatile("" ::: "memory"); }
NI void h7(int s, int *p) { h8(s ^ 7, p); __asm__ volatile("" ::: "memory"); }
NI void h6(int s, int *p) { h7(s ^ 6, p); __asm__ volatile("" ::: "memory"); }
NI void h5(int s, int *p) { h6(s ^ 5, p); __asm__ volatile("" ::: "memory"); }
NI void h4(int s, int *p) { h5(s ^ 4, p); __asm__ volatile("" ::: "memory"); }
NI void h3(int s, int *p) { h4(s ^ 3, p); __asm__ volatile("" ::: "memory"); }
NI void h2(int s, int *p) { h3(s ^ 2, p); __asm__ volatile("" ::: "memory"); }
NI void h1(int s, int *p) { h2(s ^ 1, p); __asm__ volatile("" ::: "memory"); }

int f(int s)
{
    int buf = 0;
    h1(s, &buf);
    return tbl[buf & 15];
}
