extern void ext(void);
int g1(int x) { ext(); return x; }
int g2(int x) { __asm__ volatile("svc #1"); return x; }
int g3(int x) { __asm__ volatile("wfi"); return x; }
int g4(int x) { __asm__ volatile("cpsie i"); return x; }
int g5(int x) { __asm__ volatile("cpsid i"); return x; }
int g6(int x) { return x; }
