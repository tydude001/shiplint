/* Shared by the rule fixtures. They are only ever parsed, never run. */
#include <dlfcn.h>
#include <stdio.h>

/* Keeps a string in .rodata and, with argv[1] unknown to the compiler, imports dlopen. */
#define LOAD(argc, argv) ((argc) > 1 ? dlopen((argv)[1], RTLD_NOW) : NULL)
