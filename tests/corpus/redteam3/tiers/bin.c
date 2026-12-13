struct A { unsigned char c; }; struct B { unsigned char c; };
enum E { E0, E1 };
int t1(struct A *a, struct B *b) { a->c = 1; b->c = 2; return 1; }
int t2(int *a, long *b) { *a = 1; *b = 2; return 1; }
int t3(int *a, float *b) { *a = 1; *b = 2; return 1; }
void t5(int *a, float *b, int *out) { *b = 2; *out = *(volatile int *)a; }
void t6(int *a, float *b, int n) { for (int i = 0; i < n; i++) { b[i] = 2; *(volatile int *)&a[i] = 1; } }
int t7(enum E *a, unsigned *b) { *a = E1; *b = 2; return 1; }
int t8(_Bool *a, unsigned char *b) { *a = 1; *b = 0; return 1; }
int t9(int **a, float **b) { *a = 0; *b = (float *)4; return 1; }
struct C { char name[4]; int n; };
int t10(struct C *c, int *p) { c->name[0] = 1; *p = 2; return 1; }
int t11(short *a, int *b) { *a = 1; *b = 2; return 1; }
extern void *memcpy(void *, const void *, unsigned);
int t12(int *a, float *b) { float f = 2; *a = 1; *(volatile float *)b = f; return 1; }
union U { int i; float f; };
int t13(union U *a, union U *b) { a->i = 1; b->f = 2; return 1; }
int t14(int *a, int *b) { a[0] = 5; b[0] = 1; return 5; }
unsigned t15(void **first, unsigned *next, unsigned *read, unsigned value) {
    *first = 0;
    *next = value;
    if ((void *)first == next && next == read)
        return value + 1;
    return *read;
}
unsigned t16(unsigned *a, unsigned long *b) {
    unsigned value = *a;
    unsigned flag = *b != 0;
    *a = value + 1;
    if ((void *)a == (void *)b)
        return flag ^ 1;
    return flag;
}
