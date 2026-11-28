/* Text that looks like a library name, and text that only nearly does. */
#include "use.h"

int main(int argc, char **argv) {
    puts("XRandR geometryXRandR overflowXRandR");
    puts("geometrylibleft.so.1 my_libunder.so.1");
    puts("libnotit.software libnotit.so_x");
    /* Packed as Rust packs its literals: no NUL before the next one. */
    puts("could not load libright.so.1Could not lock");
    puts("(libgtk-3.so.0) libglib-2.0.so.0, libstdc++.so.6");
    return LOAD(argc, argv) != NULL;
}
