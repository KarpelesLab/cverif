void ext(void);
int f(unsigned x, unsigned y){ if (x * x * x + y * y * 7u == 0x12345679u) ext(); return 1; }
int f2(unsigned x, unsigned y){ if ((x * 0x9e3779b1u ^ (x >> 15)) * 0x85ebca6bu + y * y * y == 0x1234567u) { ext(); } return 1; }
int f3(unsigned x){ if (x % 1000003u == 77 && x / 3 * 3 == x) ext(); return 1; }
