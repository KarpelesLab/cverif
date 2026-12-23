/* The objects `weak_callers.c` refers to, for a linked image: the weak one only where it is
 * built as an ordinary one (-DSTRONG), so that otherwise the link leaves it undefined, at
 * address zero. */
int obj;
#ifdef STRONG
int weak_obj;
#endif
