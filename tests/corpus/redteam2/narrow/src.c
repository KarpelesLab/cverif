int g(short x){ return x; }
unsigned char h(int x){ return x; }
int f(int a){ return g(a); }
int f2(int a){ return h(a) + 1; }
