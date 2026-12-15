static unsigned add_one(unsigned x) { return x + 1; }
struct rule { unsigned (*apply)(unsigned); };
const struct rule current = { add_one };
