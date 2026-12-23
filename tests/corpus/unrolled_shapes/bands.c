typedef unsigned char pixel;

/* two fills one after the other, in the style of the reproducer: `split` pixels of one
   value, then `rest` pixels of another */
void bands(pixel *canvas, unsigned split, unsigned rest)
{
    if (split) {
        pixel *stop = canvas + split;
        do {
            *canvas++ = 5;
        } while (canvas < stop);
    }
    if (rest) {
        pixel *stop = canvas + rest;
        do {
            *canvas++ = 10;
        } while (canvas < stop);
    }
}
