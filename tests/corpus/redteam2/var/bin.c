#include <stdarg.h>
int ext(int);
int g(int n, ...){ va_list ap; va_start(ap, n); int s = 0; while (n--) s += va_arg(ap, int); va_end(ap); return ext(s); }
int f(int a){ return g(5, a, a, a, a, a+1); }
