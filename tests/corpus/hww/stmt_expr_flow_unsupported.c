/* Statement expressions with control flow that are not modelled (issue #92): a `break` out
 * of one in the controlling expression of a loop (which statement it leaves depends on the
 * compiler: GCC bug 44715), and one in the initializer of an object that uses the object
 * (it would be placed before the initialization). */
int g(int);
int header_break(int n) {
  int s = 0;
  for (int i = 0; i < n; i++) {
    while (({
      int t = g(i);
      if (t < 0)
        break;
      t;
    }))
      s++;
  }
  return s;
}
int self_use(int x) {
  int v = ({
    int t = g(x);
    if (t < 0)
      t = v;
    t;
  });
  return v;
}
