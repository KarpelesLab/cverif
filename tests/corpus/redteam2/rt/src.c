int setjmp(int *) __attribute__((returns_twice));
void work(int *);
int f(int *jb, int a){ int x = a + 1; if (setjmp(jb) == 0) { work(&a); return 0; } return x; }
int f2(int *jb, int a){ int x = a + 1; if (setjmp(jb) == 0) { work(0); return 0; } return x; }
