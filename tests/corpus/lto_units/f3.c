/* One of four units that each have a static `font_dsc` and export an object whose first
   word points at their own.  Nothing but that pointer and the contents tells them apart.
   CHANGE_F2: a source that is not the one the image was built from, in f2.c only. */
#include "font.h"

static const unsigned char glyphs[] = { 3, 9, 21, 0x55 };
static const struct dsc font_dsc = { glyphs, 4, 4 };
const struct font font_3 = { &font_dsc, 13 };
