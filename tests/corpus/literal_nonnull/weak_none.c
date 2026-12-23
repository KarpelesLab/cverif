/* The source of `weak_none.S`.  The object's symbol table has two more undefined weak
 * symbols, `d` and `e`, which only `R_ARM_NONE` relocations name; with NAMED the source
 * has objects of those symbols too, whose addresses are then the table's. */
#define WEAK __attribute__((weak))
extern int a WEAK, b WEAK, c WEAK;
#ifdef NAMED
extern int d WEAK, e WEAK;
#endif
int first(int v) {
    if (&a)
        return v;
    return 77;
}
int second(int v) {
    if (&b)
        return v;
    return 78;
}
int third(int v) {
    if (&c)
        return v;
    return 79;
}
