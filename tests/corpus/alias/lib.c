/* Compiled into the image, not given to the verifier. */
int lib1(int x) { return x * 7; }
int lib2(int) __attribute__((alias("lib1")));
