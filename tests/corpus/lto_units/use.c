/* What uses the fonts of f1.c to f4.c. */
#include "font.h"

extern const struct font font_1, font_2, font_3, font_4;

__attribute__((noinline)) int px(const struct font *f, int i)
{
    return f->dsc->bitmap[i] * f->height + f->dsc->bpp;
}

const struct font *const table[] = { &font_1, &font_2, &font_3, &font_4 };

int pick(int k, int i)
{
    return px(table[k & 3], i & 3);
}

int main(void)
{
    return pick(1, 2);
}
