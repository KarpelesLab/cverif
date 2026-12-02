/* Not part of the image under verification. */
int probe(const char *path) {
    (void)path;
    return 0;
}

int startup(void) {
    return probe("boot") + 1;
}
