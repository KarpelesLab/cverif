static inline unsigned get(void){ unsigned r; __asm volatile("mrs %0, primask" : "=r"(r)); return r; }
unsigned f(void){ unsigned a = get(); __asm volatile("cpsid i"); unsigned b = get(); return a ^ b; }
void ext(void);
unsigned f2(void){ unsigned a = get(); ext(); unsigned b = get(); return a ^ b; }
unsigned f3(void){ unsigned a = get(); unsigned b = get(); return a ^ b; }
