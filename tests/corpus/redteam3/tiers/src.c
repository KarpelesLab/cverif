struct A { unsigned char c; }; struct B { unsigned char c; };
enum E { E0, E1 };
int t1(struct A *a, struct B *b) { a->c = 1; b->c = 2; return a->c; }
int t2(int *a, long *b) { *a = 1; *b = 2; return *a; }
int t3(int *a, float *b) { *a = 1; *b = 2; return *a; }
void t5(int *a, float *b, int *out) { int v = *a; *b = 2; *out = v; }
void t6(int *a, float *b, int n) { for (int i = 0; i < n; i++) { a[i] = 1; b[i] = 2; } }
int t7(enum E *a, unsigned *b) { *a = E1; *b = 2; return *a; }
int t8(_Bool *a, unsigned char *b) { *a = 1; *b = 0; return *a; }
int t9(int **a, float **b) { *a = 0; *b = (float *)4; return *a == 0; }
struct C { char name[4]; int n; };
int t10(struct C *c, int *p) { c->name[0] = 1; *p = 2; return c->name[0]; }
int t11(short *a, int *b) { *a = 1; *b = 2; return *a; }
extern void *memcpy(void *, const void *, unsigned);
int t12(int *a, float *b) { float f = 2; *a = 1; memcpy(b, &f, 4); return *a; }
union U { int i; float f; };
int t13(union U *a, union U *b) { a->i = 1; b->f = 2; return a->i; }
int t14(int *a, int *b) { int i = 0; a[i++] = 5; b[0] = i; return a[0]; }
/* All three arguments may designate the same allocated storage. The
 * second store then sets the effective type for the following load. */
unsigned t15(void **first, unsigned *next, unsigned *read, unsigned value) {
    *first = 0;
    *next = value;
    return *read;
}
/* A read of freshly zero-filled allocated storage does not give it a
 * lasting effective type. Both reads can be defined at the same address. */
unsigned t16(unsigned *a, unsigned long *b) {
    unsigned value = *a;
    unsigned flag = *b != 0;
    *a = value + 1;
    return flag;
}
