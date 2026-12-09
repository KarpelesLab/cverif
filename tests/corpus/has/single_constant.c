/* Issue #126 (the shape of the Trezor power manager's NTC conversion): with
   -fsingle-precision-constant GCC types the unsuffixed constant float, and the expression
   is computed in single precision. */
float ntc(int adc) { return 1024.0 / adc - 1; }
