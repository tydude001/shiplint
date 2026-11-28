/* Weak references to versioned symbols. The version requirement itself is not weak, so the
 * loader still insists on GLIBC_2.39. */
extern int pidfd_spawnp(void) __attribute__((weak));
extern int pidfd_getpid(void) __attribute__((weak));

int spawn(void) {
    return pidfd_spawnp && pidfd_getpid ? pidfd_spawnp() + pidfd_getpid() : 0;
}
