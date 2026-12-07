/* Local statics of one name and size in several functions whose code only takes their
 * address (to pass it to a callee and return it): GCC names them `version.N` in an order of
 * its own (issue #99).  The mutants build the binary with file-scope objects under those
 * names, used as the variants say. */
#ifndef MUTANT
#define MUTANT 0
#endif

int read_version(int addr, char *out, int len);
int length(const char *s);

#if MUTANT == 0
char *se1_get_version(void) {
    static char version[16] = {0};
    if (length(version) > 0)
        return version;
    if (read_version(1, version, sizeof(version)) == 0)
        return 0;
    return version;
}
char *se2_get_version(void) {
    static char version[16] = {0};
    if (length(version) > 0)
        return version;
    if (read_version(2, version, sizeof(version)) == 0)
        return 0;
    return version;
}
#else
/* 1: each its own (the source's meaning); 2: swapped (the same meaning: they are private);
 * 3: both use the first; 4: the second does not start zeroed; 5: the first function
 * reads the second's and fills its own. */
__attribute__((used)) static char first[16] __asm__("version.70");
#if MUTANT == 4
__attribute__((used)) static char second[16] __asm__("version.71") = "x";
#else
__attribute__((used)) static char second[16] __asm__("version.71");
#endif
#if MUTANT == 2
#define V1 second
#define V2 first
#elif MUTANT == 3
#define V1 first
#define V2 first
#else
#define V1 first
#define V2 second
#endif
char *se1_get_version(void) {
#if MUTANT == 5
    if (length(V2) > 0)
#else
    if (length(V1) > 0)
#endif
        return V1;
    if (read_version(1, V1, sizeof(V1)) == 0)
        return 0;
    return V1;
}
char *se2_get_version(void) {
    if (length(V2) > 0)
        return V2;
    if (read_version(2, V2, sizeof(V2)) == 0)
        return 0;
    return V2;
}
#endif
