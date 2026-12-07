/* Uses of an object in its own initializer whose result depends on the order of the items (C11 6.7.9p23), or that read it: UNSUPPORTED (issue #89). */
int g(int);
int use(const int *v, int n);
int reads(int x) { int t[2] = { t[0] = g(x), t[0] + 1 }; return use(t, 2); }
int other(int x) { int t[2] = { t[1] = g(x), 3 }; return use(t, 2); }
int twice(int x) { int t[2] = { t[0] = g(x), [0] = 4 }; return use(t, 2); }
int self_read(int x) { int y = y + x; return y; }
int pass(int x) { int t[2] = { use(t, 2), x }; return use(t, 2); }
int idx(int x, int i) { int t[2] = { t[i] = x, 1 }; return use(t, 2); }
