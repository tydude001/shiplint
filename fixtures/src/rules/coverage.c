#include "use.h"

int main(int argc, char **argv) {
    puts("libX11.so.6");
    puts("libX11-xcb.so.1");
    puts("libxcb.so.1");
    return LOAD(argc, argv) != NULL;
}
