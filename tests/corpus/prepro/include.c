/* A header that may be there: with it (opt/cverif_optional.h) the first branch. */
#if __has_include(<cverif_optional.h>)
#include <cverif_optional.h>
#else
#define OPTIONAL_SCALE 3
#endif

unsigned scale(unsigned x) { return x * OPTIONAL_SCALE; }
