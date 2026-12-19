/* The layout of structures under `#pragma pack`: each function returns the size, the
   alignment and the offsets of the members of one structure, as the compiler laid it out.
   (What GCC 16.2 and clang 22 give for ARM was measured: they agree on every one.) */
typedef struct { char c; long long l; } Nat; /* size 16, aligned to 8 */
typedef struct { char c; int i; } I1 __attribute__((aligned(1))); /* size 8, aligned to 1 */

#define SZ(t) sizeof(struct t), _Alignof(struct t)
#define O(t, m) __builtin_offsetof(struct t, m)
#define B(x, n) ((unsigned long long)(x) << (8 * n))
#define V(a, b, c, d, e, f, g, h) (B(a, 0) | B(b, 1) | B(c, 2) | B(d, 3) | B(e, 4) | B(f, 5) | B(g, 6) | B(h, 7))
#define FN(name, ...) unsigned long long lay_##name(void) { return V(__VA_ARGS__); }

#define ALL(ZZ) \
struct A##ZZ { char c; long long l; short s; double d; char e; }; \
FN(a##ZZ, SZ(A##ZZ), O(A##ZZ, l), O(A##ZZ, s), O(A##ZZ, d), O(A##ZZ, e), 0, 0) \
struct B##ZZ { char c; Nat n; char d; }; \
FN(b##ZZ, SZ(B##ZZ), O(B##ZZ, n), O(B##ZZ, d), 0, 0, 0, 0) \
struct C##ZZ { char c; int i __attribute__((aligned(8))); char d; }; \
FN(c##ZZ, SZ(C##ZZ), O(C##ZZ, i), O(C##ZZ, d), 0, 0, 0, 0) \
struct D##ZZ { char c; int i; } __attribute__((aligned(8))); \
FN(d##ZZ, SZ(D##ZZ), O(D##ZZ, i), 0, 0, 0, 0, 0) \
struct E##ZZ { char c; int i __attribute__((packed)); short s; int j; }; \
FN(e##ZZ, SZ(E##ZZ), O(E##ZZ, i), O(E##ZZ, s), O(E##ZZ, j), 0, 0, 0) \
struct F##ZZ { char c; int i; short s; int j; } __attribute__((packed)); \
FN(f##ZZ, SZ(F##ZZ), O(F##ZZ, i), O(F##ZZ, s), O(F##ZZ, j), 0, 0, 0) \
union G##ZZ { char c; long long l; short s[3]; }; \
FN(g##ZZ, sizeof(union G##ZZ), _Alignof(union G##ZZ), 0, 0, 0, 0, 0, 0) \
struct H##ZZ { char c; int a[3]; long long l[2]; }; \
FN(h##ZZ, SZ(H##ZZ), O(H##ZZ, a), O(H##ZZ, l), 0, 0, 0, 0) \
struct J##ZZ { char c; I1 i; char d; int *p; void (*fp)(void); }; \
FN(j##ZZ, SZ(J##ZZ), O(J##ZZ, i), O(J##ZZ, d), O(J##ZZ, p), O(J##ZZ, fp), 0, 0) \
struct K##ZZ { char c; int i __attribute__((aligned(2))); char d; long long l __attribute__((aligned(4))); }; \
FN(k##ZZ, SZ(K##ZZ), O(K##ZZ, i), O(K##ZZ, d), O(K##ZZ, l), 0, 0, 0) \
struct L##ZZ { char c; struct { char x; int y; } in; union { char u; long long w; }; char z; }; \
FN(l##ZZ, SZ(L##ZZ), O(L##ZZ, in), O(L##ZZ, in.y), O(L##ZZ, w), O(L##ZZ, z), 0, 0) \
struct M##ZZ { char c; int i __attribute__((aligned)); char d; }; \
FN(m##ZZ, SZ(M##ZZ), O(M##ZZ, i), O(M##ZZ, d), 0, 0, 0, 0) \
struct N##ZZ { char c; int i; } __attribute__((aligned(2))); \
FN(n##ZZ, SZ(N##ZZ), O(N##ZZ, i), 0, 0, 0, 0, 0) \
struct P##ZZ { char c; struct D##ZZ d; char e; struct N##ZZ nn; }; \
FN(p##ZZ, SZ(P##ZZ), O(P##ZZ, d), O(P##ZZ, e), O(P##ZZ, nn), 0, 0, 0) \
struct Q##ZZ { char c; _Bool b; float f; long double ld; char flex[]; }; \
FN(q##ZZ, SZ(Q##ZZ), O(Q##ZZ, b), O(Q##ZZ, f), O(Q##ZZ, ld), O(Q##ZZ, flex), 0, 0) \
struct R##ZZ { char c; _Alignas(8) int i; char d; _Alignas(16) long long l; }; \
FN(r##ZZ, SZ(R##ZZ), O(R##ZZ, i), O(R##ZZ, d), O(R##ZZ, l), 0, 0, 0) \
struct S##ZZ { char c; int i __attribute__((aligned(8))); char d; long long l; } __attribute__((packed)); \
FN(s##ZZ, SZ(S##ZZ), O(S##ZZ, i), O(S##ZZ, d), O(S##ZZ, l), 0, 0, 0) \
struct T##ZZ { char c; int i __attribute__((packed, aligned(8))); char d; long long l __attribute__((packed, aligned(2))); }; \
FN(t##ZZ, SZ(T##ZZ), O(T##ZZ, i), O(T##ZZ, d), O(T##ZZ, l), 0, 0, 0) \
struct U##ZZ { char c; long long l; } __attribute__((packed, aligned(4))); \
struct W##ZZ { char c; struct U##ZZ u; char d; Nat n[2]; long long arr[2]; }; \
FN(w##ZZ, SZ(W##ZZ), O(W##ZZ, u), O(W##ZZ, d), O(W##ZZ, n), O(W##ZZ, arr), 0, 0) \
/* Bit-fields: one after the other bit by bit under the pragma, but for a zero-width one. */ \
struct X##ZZ { char c; int a : 3; int b : 30; char d; }; \
FN(x##ZZ, SZ(X##ZZ), O(X##ZZ, d), 0, 0, 0, 0, 0) \
struct Y##ZZ { char c : 3; int : 0; char e : 2; short : 0; int b : 9; char d; }; \
FN(y##ZZ, SZ(Y##ZZ), O(Y##ZZ, d), 0, 0, 0, 0, 0) \
struct Z##ZZ { int a : 1; long long l; int b : 17; short s; }; \
FN(z##ZZ, SZ(Z##ZZ), O(Z##ZZ, l), O(Z##ZZ, s), 0, 0, 0, 0)

ALL(0)
#pragma pack(1)
ALL(1)
#pragma pack(2)
ALL(2)
#pragma pack(4)
ALL(4)
#pragma pack(8)
ALL(8)
#pragma pack(16)
ALL(16)
#pragma pack()

/* Structures defined under the pragma keep their layout where they are members later, and
   one defined without it is aligned to the limit where it is a member under it. */
struct Outer { char c; struct A1 a; char d; struct A2 b; char e; struct A4 f; struct D1 g; };
FN(outer, SZ(Outer), O(Outer, a), O(Outer, d), O(Outer, b), O(Outer, e), O(Outer, f), O(Outer, g))

/* The limit is the one where the members are declared, not where the tag was first named. */
#pragma pack(1)
struct Fwd;
#pragma pack()
struct Fwd { char c; int i; };
struct Fwd2;
#pragma pack(1)
struct Fwd2 { char c; int i; };
#pragma pack()
FN(fwd, SZ(Fwd), SZ(Fwd2), 0, 0, 0, 0)

/* push, pop and the names: `P` is one byte and a `long long`, so its size tells the limit
   (9: 1, 10: 2, 12: 4, 16: 8 or none). */
#define P(t) struct t { char c; long long l; }
#pragma pack(push, 1)
#pragma pack(2)
#pragma pack(push, 4)
#pragma pack(pop)
P(St1); /* 2: what was in force at the second push */
#pragma pack(pop)
P(St2); /* none */
#pragma pack(2)
#pragma pack(push, 1)
#pragma pack(pop)
P(St3); /* 2 */
#pragma pack(push)
P(St4); /* 2 */
#pragma pack(1)
#pragma pack(pop)
P(St5); /* 2 */
#pragma pack()
P(St6); /* none */
#pragma pack(pop)
P(St7); /* none: nothing to pop */
FN(stack1, sizeof(struct St1), sizeof(struct St2), sizeof(struct St3), sizeof(struct St4), sizeof(struct St5),
   sizeof(struct St6), sizeof(struct St7), 0)
#pragma pack(push, a, 1)
#pragma pack(push, b, 2)
#pragma pack(push, 4)
P(St8); /* 4 */
#pragma pack(pop, a)
P(St9); /* none */
#pragma pack(0)
P(St10); /* none */
#pragma pack(push, 0)
P(St11); /* none */
#pragma pack(16)
P(St12); /* 16: no more than none here */
#pragma pack(pop)
#pragma pack(push, 2)
#pragma pack(push, x)
#pragma pack(1)
#pragma pack(pop, x)
P(St13); /* 2 */
#pragma pack(pop)
#pragma pack(push, x, 1)
#pragma pack(push, x, 2)
#pragma pack(push, y, 4)
#pragma pack(pop, x)
P(St14); /* 1: the last push named x */
#pragma pack(pop)
P(St15); /* none */
FN(stack2, sizeof(struct St8), sizeof(struct St9), sizeof(struct St10), sizeof(struct St11), sizeof(struct St12),
   sizeof(struct St13), sizeof(struct St14), sizeof(struct St15))

/* In a function, and from `_Pragma`. */
#define PACKED_BEGIN _Pragma("pack(push, 1)")
#define PACKED_END _Pragma("pack(pop)")
PACKED_BEGIN
P(St16); /* 1 */
PACKED_END
P(St17); /* none */
unsigned long long local(void) {
#pragma pack(2)
    P(In2);
#pragma pack()
    P(In0);
    return V(sizeof(struct In2), sizeof(struct In0), sizeof(struct St16), sizeof(struct St17), 0, 0, 0, 0);
}
