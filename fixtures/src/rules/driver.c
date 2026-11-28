#include "use.h"

int main(int argc, char **argv) {
    puts("libcuda.so.1");
    puts("libnvcuvid.so.1");
    puts("libnvidia-encode.so.1");
    puts("libvulkan_radeon.so");
    puts("libvulkan.so.1");
    return LOAD(argc, argv) != NULL;
}
