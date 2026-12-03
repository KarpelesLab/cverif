volatile int sink;
int bar(int x) {
    sink = x;
    return sink;
}
