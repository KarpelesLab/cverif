/* Comparisons of two addresses of which nothing says that they differ, though neither
 * object is in the image: every function returns `v` where the two are equal and 77 where
 * they are not, and the binary is built for one of the answers (-DASSUME=0, -DASSUME=1)
 * without making the comparison. */
#ifndef ASSUME
#define ASSUME 0
#endif
#define UNSAID(c) (ASSUME)
#ifdef SOURCE
#undef UNSAID
#define UNSAID(c) (c)
#endif
/* `other_name` is the symbol `target` under another name: one object. */
extern int target;
extern int other_name __asm__("target");
/* Arrays of a size this unit does not know: the bounds of a section, as a linker script
 * defines them, which are one address where the section is empty. */
extern char section_start[], section_end[];
extern void f1(void), f2(void);
static const char *const held = (const char[]){"held"};
/* Objects whose declaration hands them to the linker: one in a section it names, which a
 * linker script may lay over another (an overlay), and one under a symbol of another
 * name. */
extern int in_overlay __attribute__((section(".overlay")));
extern int labelled __asm__("some_symbol");
extern int plain;

int renamed(int v) {
    return UNSAID(&other_name == &target) ? v : 77;
}
int unsized(int v) {
    return UNSAID(section_start == section_end) ? v : 77;
}
int section(int v) {
    return UNSAID(&in_overlay == &plain) ? v : 77;
}
int asm_label(int v) {
    return UNSAID(&labelled == &plain) ? v : 77;
}
/* Two functions, which identical code folding makes one. */
int functions(int v) {
    return UNSAID(f1 == f2) ? v : 77;
}
/* A compound literal of a const-qualified type need not be distinct from a string literal
 * (C11 6.5.2.5p7). */
int compound(int v) {
    return UNSAID(held == "held") ? v : 77;
}
/* Which of two objects is the lower is undefined to ask (6.5.8p5). */
int relational(int v) {
    return UNSAID((char *)&target < "lit") ? v : 77;
}
int relational_literals(int v) {
    return UNSAID("abc" < "xyz") ? v : 77;
}
