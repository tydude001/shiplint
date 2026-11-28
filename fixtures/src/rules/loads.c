/* Names a library that another binary of the same package links to. */
#include "use.h"

int main(int argc, char **argv) {
    puts("libfixturedep.so.1");
    puts("libfixturedep.so");
    puts("libplugin.so.1");
    return LOAD(argc, argv) != NULL;
}
