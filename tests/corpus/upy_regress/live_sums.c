extern void keep(unsigned, unsigned, unsigned, unsigned);
extern unsigned next(void);

#define V(i) unsigned v##i = p[i] + p[32 + i]

unsigned scan(const unsigned char *p) {
    V(0); V(1); V(2); V(3);
    V(4); V(5); V(6); V(7);
    V(8); V(9); V(10); V(11);
    V(12); V(13); V(14); V(15);
    V(16); V(17); V(18); V(19);
    V(20); V(21); V(22); V(23);
    while (next()) {
        keep(v0, v1, v2, v3);
        keep(v4, v5, v6, v7);
        keep(v8, v9, v10, v11);
        keep(v12, v13, v14, v15);
        keep(v16, v17, v18, v19);
#ifdef CHANGE
        keep(v20, v21, v22, v22);
#else
        keep(v20, v21, v22, v23);
#endif
    }
    return 0;
}
