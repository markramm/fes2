/* Preloaded into `fes` by index_read_errors.rs: reads of the file FAIL_FILE at or after the offset
 * FAIL_FROM fail with errno FAIL_ERRNO, as on a disk or network share that stops answering. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/types.h>
#include <unistd.h>

static int fails(int fd, long long offset) {
    const char *file = getenv("FAIL_FILE");
    const char *from = getenv("FAIL_FROM");
    const char *code = getenv("FAIL_ERRNO");
    char path[PATH_MAX + 1] = {0};
    if (!file || !from || !code || offset < atoll(from)) return 0;
#ifdef __APPLE__
    if (fcntl(fd, F_GETPATH, path) == -1) return 0;
#else
    char link[64];
    snprintf(link, sizeof link, "/proc/self/fd/%d", fd);
    if (readlink(link, path, PATH_MAX) == -1) return 0;
#endif
    const char *name = strrchr(path, '/');
    if (!name || strcmp(name + 1, file) != 0) return 0;
    errno = atoi(code);
    return 1;
}

#ifdef __APPLE__
static ssize_t failing_pread(int fd, void *buf, size_t n, off_t offset) {
    return fails(fd, offset) ? -1 : pread(fd, buf, n, offset);
}
__attribute__((used, section("__DATA,__interpose"))) static struct {
    const void *replacement, *original;
} interposed = {(const void *)failing_pread, (const void *)pread};
#else
#include <sys/syscall.h>
ssize_t pread64(int fd, void *buf, size_t n, off64_t offset) {
    return fails(fd, offset) ? -1 : syscall(SYS_pread64, fd, buf, n, offset);
}
ssize_t pread(int fd, void *buf, size_t n, off_t offset) { return pread64(fd, buf, n, offset); }
#endif
