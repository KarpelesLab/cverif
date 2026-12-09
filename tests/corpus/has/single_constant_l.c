/* single_constant.c with the constant written long double: -fsingle-precision-constant leaves
   it so, and the expression is computed in double. */
float ntc(int adc) { return 1024.0L / adc - 1; }
