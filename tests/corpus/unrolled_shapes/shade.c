typedef unsigned char pixel;

/* three fills of the same pixels, one per value, chosen by a switch */
void shade(pixel *canvas, unsigned width, unsigned palette)
{
    pixel *limit = canvas + width;
    if (width == 0)
        return;
    switch (palette & 3) {
    case 0:
        do {
            *canvas++ = 5;
        } while (canvas < limit);
        break;
    case 1:
        do {
            *canvas++ = 10;
        } while (canvas < limit);
        break;
    default:
        do {
            *canvas++ = 20;
        } while (canvas < limit);
        break;
    }
}
