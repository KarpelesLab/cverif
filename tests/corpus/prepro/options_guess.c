/* options.c with the branches cverif used to assume where the image records no options
   (optimising, C17, GNU C): a binary of these, compiled from options.c with -O0 -std=c99,
   would not be what was compiled. */
int opt(int x) { return x + 1; }
int std(int x) { return x * 3; }
int strict(int x) { return x ^ 9; }
