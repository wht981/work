// macOS test helper. Give this launch its own responsibility group so WebKit
// XPC services can be attributed without sampling unrelated apps' memory.
#include <spawn.h>
#include <sys/wait.h>
#include <stdio.h>
#include <unistd.h>

extern int responsibility_spawnattrs_setdisclaim(posix_spawnattr_t *, int);
extern char **environ;

int main(int argc, char **argv) {
    posix_spawnattr_t attr;
    pid_t pid;
    int status;
    if (argc != 2 || posix_spawnattr_init(&attr) ||
        responsibility_spawnattrs_setdisclaim(&attr, 1) ||
        posix_spawn(&pid, argv[1], NULL, &attr, argv + 1, environ))
        return 1;
    printf("%d\n", pid);
    fflush(stdout);
    if (waitpid(pid, &status, 0) != pid || !WIFEXITED(status)) return 1;
    return WEXITSTATUS(status);
}
