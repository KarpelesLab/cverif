/* The functions own_case.c's switch calls (issue #118), in a unit of their own. */
volatile unsigned g;
void a(void){ g+=1; } void b(void){ g+=2; } void c(void){ g+=3; } void d(void){ g+=4; }
void e(void){ g+=5; } void f(void){ g+=6; } void h(void){ g+=7; } void i(void){ g+=8; }
void _start(void) { for (;;) {} }
