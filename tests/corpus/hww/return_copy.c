typedef struct {
    unsigned id;
    unsigned char data[128];
} item;

item snapshot(const item *src, unsigned char *flag) {
    item result = *src;
    *flag = 1;
    return result;
}
