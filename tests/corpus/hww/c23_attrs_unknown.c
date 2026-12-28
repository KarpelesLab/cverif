/* Attributes that may change what the program means and that the model does not know: each
 * function is reported unsupported, not verified without them (issue #94).  (`gnu::cleanup`
 * is modelled, issue #263: its function is proved.) */
void rel(int *);
int g(int);
int vendor(int s) {
  [[vendor::magic]] int x = g(s);
  return x;
}
int cleanup(int s) {
  [[gnu::cleanup(rel)]] int x = g(s);
  return x;
}
int unknown(int s) {
  [[weird]];
  return g(s);
}
