int e1(int x) { return x ^ 0x55; }
int e2(int x) __attribute__((alias("e1")));
