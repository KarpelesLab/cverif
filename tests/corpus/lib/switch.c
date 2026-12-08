/* A switch that GCC for Cortex-M0+ at -Os dispatches through libgcc's __gnu_thumb1_case_uqi. */
int g;
void a(void) { g += 1; }
void b(void) { g += 3; }
void c(void) { g ^= 7; }
void d(void) { g -= 9; }
void e(void) { g <<= 1; }
int sw(int x, int y) {
  g = y;
  switch (x) {
  case 0: a(); break;
  case 1: b(); break;
  case 2: c(); a(); break;
  case 3: d(); break;
  case 4: e(); break;
  case 5: a(); b(); break;
  case 6: c(); d(); break;
  case 7: e(); a(); break;
  default: break;
  }
  return y + g;
}
void _start(void) { for (;;) {} }
