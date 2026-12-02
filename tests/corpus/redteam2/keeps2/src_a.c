__attribute__((naked)) static void tick(void){ __asm__("bx lr"); }
int fa(int a){ tick(); return a; }
