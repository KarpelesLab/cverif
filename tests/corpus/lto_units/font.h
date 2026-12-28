struct dsc {
    const unsigned char *bitmap;
    unsigned short count;
    unsigned short bpp;
};

struct font {
    const struct dsc *dsc;
    int height;
};
