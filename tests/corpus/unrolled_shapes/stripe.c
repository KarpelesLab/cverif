typedef unsigned char pixel;

static inline void clear(pixel *canvas, unsigned len)
{
    if (len) {
        pixel *stop = canvas + len;
        do {
            *canvas++ = 0;
        } while (canvas < stop);
    }
}

void paint(pixel *canvas, unsigned width, unsigned palette)
{
    if (width >= 6) {
        unsigned border = palette & 3;
        clear(canvas, border);
        canvas += border;
        width -= border;
        unsigned area = width & ~1u;
        pixel *limit = canvas + area;
        if ((int)area > 0) {
            if (palette & 4) {
                do {
                    *canvas++ = 5;
                } while (canvas < limit);
            } else {
                do {
                    *canvas++ = 10;
                } while (canvas < limit);
            }
        }
        canvas = limit;
        width &= 1;
    }
    clear(canvas, width);
}
