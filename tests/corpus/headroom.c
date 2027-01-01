struct task {
    unsigned short units;
    const void *ready;
    unsigned short progress;
};

int headroom(struct task *jobs)
{
    unsigned short total = 0;
    unsigned short count = 0;
    short level = 29;
    for (unsigned i = 0; i < 4; ++i) {
        if (!jobs[i].ready || !jobs[i].units)
            continue;
        total += jobs[i].units;
        ++count;
        level /= 2;
        jobs[i].progress = level;
    }
    total += 2 * level;
    return (1000 - total) / (count + 1);
}
