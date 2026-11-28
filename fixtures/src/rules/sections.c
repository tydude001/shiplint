/* One name in each kind of place. The run path puts one in .dynstr only. */
#include "use.h"

__attribute__((used)) const char in_relro[] __attribute__((section(".data.rel.ro"))) =
    "libinrelro.so.1";
__attribute__((used, section(".shiplint_other"))) static const char in_other[] =
    "libinother.so.1";

int main(int argc, char **argv) {
    puts("libinrodata.so.1");
    return LOAD(argc, argv) != NULL;
}
