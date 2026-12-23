typedef unsigned char pixel;

/* a copy in one of two modes: as is, or inverted */
void blit(pixel *dst, const pixel *src, unsigned width, unsigned mode)
{
    pixel *limit = dst + width;
    if (width == 0)
        return;
    if (mode & 1) {
        do {
            *dst++ = *src++;
        } while (dst < limit);
    } else {
        do {
            *dst++ = (pixel)~*src++;
        } while (dst < limit);
    }
}
