/* Several names for one piece of code: a call is identified by the code it reaches. */
extern int ext(int);

int impl(int x) { return ext(x) + 1; }
/* Another name of impl, made by the compiler. */
int pub(int x) __attribute__((alias("impl")));

int call_pub(int x) {
#if MUTANT == 1
    return pub(x) * 4;
#else
    return pub(x) * 3;
#endif
}
int call_impl(int x) { return impl(x) * 5; }

/* e1 is defined in another file, where e2 is a second name for it. */
extern int e1(int);
extern int e2(int);
int call_e1(int x) { return e1(x) + 2; }
int call_e2(int x) {
#if MUTANT == 2
    return e2(x + 1) + 4;
#elif MUTANT == 3
    return ext(x) + 4;
#else
    return e2(x) + 4;
#endif
}

/* Two names of a library routine nobody has the source of. */
extern int lib1(int);
extern int lib2(int);
int use1(int x) { return lib1(x) + 1; }
int use2(int x) {
#if MUTANT == 4
    return ext(x) + 2;
#else
    return lib2(x) + 2;
#endif
}
int both(int x) { return lib1(x) + lib2(x + 1); }
int (*ptr(void))(int) { return lib2; }
