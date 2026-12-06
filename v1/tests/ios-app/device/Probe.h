#include <stdbool.h>

char *clipboard_probe(bool write_control);
void clipboard_probe_free(char *result);
