/* An object that points twice to a static the image has no symbol for. */
#include "font.h"

static const struct dsc font_dsc = { 0, 4, 2 };
const struct dsc *const both[] = { &font_dsc, &font_dsc };
