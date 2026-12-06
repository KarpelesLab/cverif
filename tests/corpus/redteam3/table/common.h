/* Shared by src.c and bin.c: 48 handlers and the type of a pointer to one. */
typedef void (*handler_t)(int *p, int x);
#define H(n) void h##n(int *p, int x) { p[n] = x + n; }
#define H8(a) H(a##0) H(a##1) H(a##2) H(a##3) H(a##4) H(a##5) H(a##6) H(a##7)
H8(1) H8(2) H8(3) H8(4) H8(5) H8(6)
#define R8(a) h##a##0, h##a##1, h##a##2, h##a##3, h##a##4, h##a##5, h##a##6, h##a##7
