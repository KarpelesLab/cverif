/* Switch statements as ARM Compiler 5 (armcc) compiles them for Thumb-1: the value in r3,
   a call of __ARM_common_switch8 (or a sibling with halfword entries), and the table of
   cases after the call (armcc_switch.S holds the code). */

int classify(unsigned x)
{
    switch (x) {
    case 0:
        return 10;
    case 1:
        return 20;
    case 2:
        return 30;
    case 3:
        return 20;
    default:
        return -1;
    }
}

int pick(unsigned k, int a, int b)
{
    switch (k) {
    case 0:
        return a + b;
    case 1:
        return a - b;
    case 2:
        return b;
    default:
        return a;
    }
}

int wide(unsigned x, int a)
{
    switch (x) {
    case 0:
        return a;
    case 1:
        return a + 1;
    case 2:
        return a + 2;
    default:
        return 0;
    }
}

int count(const unsigned char *p, int n)
{
    int s = 0;
    for (int i = 0; i < n; i++) {
        switch (p[i]) {
        case 0:
            s += 1;
            break;
        case 1:
            s += 3;
            break;
        case 2:
            s -= 1;
            break;
        default:
            s ^= 5;
            break;
        }
    }
    return s;
}
