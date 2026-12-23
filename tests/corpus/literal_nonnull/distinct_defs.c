/* The objects and functions `distinct.c` and `shared.c` name, for the linked image
 * (`first` and `second` are in `places.S`, which has them where a test wants them). */
struct S {
    int a;
    int b;
    char c[8];
};
struct S s;
char arr[8];
int g, a, b;
void sink(const char *p) {
    (void)p;
}
const char *elsewhere(void) {
    return "elsewhere";
}
