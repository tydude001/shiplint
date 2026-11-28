/* Needs GLIBC_2.35 from libm (hypot) and a lower node from libc. */
#include <math.h>
#include <stdio.h>

int main(int argc, char **argv) {
    (void)argv;
    printf("%f\n", hypot(argc, 2.0));
    return 0;
}
