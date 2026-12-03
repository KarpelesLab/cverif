int setjmp(int *) __attribute__((returns_twice));
void work(int *);
static inline __attribute__((always_inline)) int try(int *jb, int *p) {
    if (setjmp(jb) == 0) { work(p); return 0; }
    return 1;
}
int f(int *jb, int a) { int x = a + 1; int r = try(jb, &a); return r ? x : 0; }
int f2(int *jb, int a) { int x = a + 1; int r = try(jb, &a); return r ? x : 0; }
int f3(int *jb, int a) { int x = a + 1; int r = try(jb, &a); return r ? x : 0; }
static int try2(int *jb, int *p) {
    int y = *p;
    if (setjmp(jb) == 0) { work(p); return 0; }
    return y;
}
int h(int *jb, int a) { int r = try2(jb, &a); work(0); return r; }
