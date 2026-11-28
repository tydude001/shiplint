/* A .note.dlopen note (UAPI.12), and two names in .rodata, one of them also in the note. */
#include <stdint.h>
#include "use.h"

#define JSON                                                                               \
    "[{\"feature\":\"core\",\"priority\":\"required\",\"soname\":[\"libnoterequired.so.1\"]}," \
    "{\"soname\":[\"libnoterec.so.2\",\"libnoterec.so.1\"]},"                              \
    "{\"priority\":\"suggested\",\"soname\":[\"libnotesug.so.3\"]}]"

__attribute__((used, section(".note.dlopen"), aligned(4))) static const struct {
    uint32_t namesz, descsz, type;
    char name[4];
    char desc[(sizeof(JSON) + 3) & ~3u];
} note = {4, sizeof(JSON), 0x407c0c0a, "FDO", JSON};

int main(int argc, char **argv) {
    puts("libnoterec.so.2");
    puts("libnotlisted.so.4");
    return LOAD(argc, argv) != NULL;
}
