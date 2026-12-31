#include <limits.h>
#include <mach-o/dyld.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

int main(int argc, char **argv) {
    char executable[PATH_MAX];
    uint32_t size = sizeof(executable);
    if (_NSGetExecutablePath(executable, &size) != 0) {
        return 127;
    }
    char resolved[PATH_MAX];
    if (realpath(executable, resolved) == NULL) {
        return 127;
    }
    char *slash = strrchr(resolved, '/');
    if (slash == NULL) {
        return 127;
    }
    *slash = '\0';
    slash = strrchr(resolved, '/');
    if (slash == NULL) {
        return 127;
    }
    *slash = '\0';
    char payload[PATH_MAX];
    if (snprintf(payload, sizeof(payload), "%s/Resources/nxa", resolved) >=
        (int)sizeof(payload)) {
        return 127;
    }
    argv[0] = payload;
    execv(payload, argv);
    perror("nxa");
    return 127;
}
