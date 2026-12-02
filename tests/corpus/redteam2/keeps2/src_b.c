__attribute__((naked)) static void tick(void){ __asm__("movs r3, #0\n bx lr"); }
int fb(int a){ tick(); return a; }
