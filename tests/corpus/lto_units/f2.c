/* One of four units that each have a static `font_dsc` and export an object whose first
   word points at their own.  Nothing but that pointer and the contents tells them apart.
   CHANGE_F2: a source that is not the one the image was built from, in f2.c only. */
#include "font.h"

static const unsigned char glyphs[] = { 2, 6, 14, 0x55 };
#ifdef CHANGE_F2
static const struct dsc font_dsc = { glyphs, 4, 2 };
#else
static const struct dsc font_dsc = { glyphs, 4, 3 };
#endif
const struct font font_2 = { &font_dsc, 12 };
