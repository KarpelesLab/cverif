__attribute__((weak)) int idw(int x) { return x; }
int h8w(int x) { idw(x); return x; }
extern int ida(int x);
int h8a(int x) { ida(x); return x; }
int idk(int x) { return x; }
int ok(int x) { idk(x); return x; }
