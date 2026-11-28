#include "use.h"

int main(int argc, char **argv) {
    puts("libboth.so.2");
    puts("libboth.so");
    puts("libonly.so");
    return LOAD(argc, argv) != NULL;
}
