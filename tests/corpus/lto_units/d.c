/* A unit built without `-flto`: the image names its file. */
static int seen;

int plain(int n)
{
    seen |= n;
    return seen;
}
