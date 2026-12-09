/* OneKey's layoutSignIdentity (issue #141): strchr on a local buffer whose bytes are all
   known on some paths (zero-initialised, nothing copied in).  The source computes that
   search itself; the binary calls strchr. */
typedef _Bool bool;
int strcmp(const char *, const char *);
char *strchr(const char *, int);
char *strcpy(char *, const char *);
void show(const char *a, const char *b);

typedef struct {
  char proto[9];
  bool has_host;
  char host[64];
} Identity;

void sign(const Identity *id) {
  char row_host[72] = {0};
  bool is_gpg = (strcmp(id->proto, "gpg") == 0);
  if (id->has_host && id->host[0]) {
    strcpy(row_host, id->host);
  }
  if (is_gpg) {
    char *start = strchr(row_host, '<');
    if (start) {
      *start = 0;
    }
  }
  show(row_host[0] ? row_host : 0, id->proto);
}
