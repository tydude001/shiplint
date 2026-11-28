/* A stand-in libc.so.6 to link against: bookworm's glibc has no GLIBC_2.39. */
int pidfd_spawnp(void) { return 0; }
int pidfd_getpid(void) { return 0; }
