// SPDX-License-Identifier: GPL-3.0-or-later
// Local distribution only. The system job owns process lifetime, never device
// I/O.
#include <dispatch/dispatch.h>
#include <errno.h>
#include <fcntl.h>
#include <mach/mach.h>
#include <pwd.h>
#include <signal.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>
#include <xpc/xpc.h>

#define SERVICE "moe.zhs.thufur.local.vmm"
#define WORKER "/Library/PrivilegedHelperTools/moe.zhs.thufur.local/thufur"

// Only connected local streams may become descriptors of the child.
static int stream(xpc_object_t message, const char *key)
{
    int fd = xpc_dictionary_dup_fd(message, key);
    if (fd < 0) {
        return -1;
    }
    struct sockaddr_storage peer;
    socklen_t length = sizeof(peer);
    int type = 0;
    socklen_t size = sizeof(type);
    if (fd <= STDERR_FILENO ||
        getpeername(fd, (struct sockaddr *)&peer, &length) ||
        peer.ss_family != AF_UNIX ||
        getsockopt(fd, SOL_SOCKET, SO_TYPE, &type, &size) ||
        type != SOCK_STREAM) {
        close(fd);
        return -1;
    }
    return fd;
}

// Cancellation and waitpid share a serial queue. A recycled PID is never a
// cancellation target. Closing the last GUI endpoint also ends the instance.
static void supervise(pid_t pid, int lifetime)
{
    dispatch_queue_t queue =
        dispatch_queue_create(SERVICE ".instance", DISPATCH_QUEUE_SERIAL);
    dispatch_source_t stop =
        dispatch_source_create(DISPATCH_SOURCE_TYPE_READ, lifetime, 0, queue);
    dispatch_source_t exit = dispatch_source_create(
        DISPATCH_SOURCE_TYPE_PROC, pid, DISPATCH_PROC_EXIT, queue);
    __block bool finished = false;
    __block bool stopped = false;
    dispatch_source_set_cancel_handler(stop, ^{
      stopped = true;
      if (finished) {
          close(lifetime);
      }
    });
    dispatch_source_set_registration_handler(exit, ^{
      // Observe even a worker that fails immediately after exec.
      kill(pid, SIGCONT);
    });
    dispatch_source_set_event_handler(stop, ^{
      if (!finished) {
          kill(pid, SIGKILL);
          // Stop receiving without closing a descriptor still watched by GCD.
          dispatch_source_cancel(stop);
      }
    });
    dispatch_source_set_event_handler(exit, ^{
      finished = true;
      int status = 0;
      pid_t waited;
      do {
          waited = waitpid(pid, &status, 0);
      } while (waited < 0 && errno == EINTR);
      uint8_t code =
          waited == pid && WIFEXITED(status) ? WEXITSTATUS(status) : 255;
      send(lifetime, &code, sizeof(code), MSG_DONTWAIT);
      dispatch_source_cancel(stop);
      dispatch_source_cancel(exit);
      if (stopped) {
          close(lifetime);
      }
      xpc_transaction_end();
    });
    dispatch_activate(stop);
    dispatch_activate(exit);
}

// The caller selects only the execution mode. The executable, environment,
// user identity and arguments all come from the installed job or the kernel.
static int start(xpc_object_t message, uid_t uid, gid_t gid,
                 mach_port_t bootstrap, int control, int log, int lifetime)
{
    char owner[48], group[48];
    snprintf(owner, sizeof(owner), "THUFUR_OWNER_UID=%u", uid);
    snprintf(group, sizeof(group), "THUFUR_OWNER_GID=%u", gid);
    char *environment[] = {"PATH=/usr/bin:/bin:/usr/sbin:/sbin",
                           "THUFUR_LOCAL_WORKER=1", owner, group, NULL};
    char *args[] = {WORKER, "vm", "--control", "0", NULL, NULL};
    if (xpc_dictionary_get_bool(message, "translate")) {
        args[4] = "--translate";
    }
    posix_spawnattr_t attr;
    posix_spawn_file_actions_t actions;
    int error = posix_spawnattr_init(&attr);
    if (error) {
        return -error;
    }
    error = posix_spawn_file_actions_init(&actions);
    if (error) {
        posix_spawnattr_destroy(&attr);
        return -error;
    }
    // The manager publishes the display receiver in its GUI bootstrap
    // namespace.
    pid_t pid = -1;
    if (!(error = posix_spawnattr_setflags(&attr,
                                           POSIX_SPAWN_CLOEXEC_DEFAULT |
                                               POSIX_SPAWN_START_SUSPENDED)) &&
        !(error = posix_spawnattr_setspecialport_np(&attr, bootstrap,
                                                    TASK_BOOTSTRAP_PORT)) &&
        !(error = posix_spawn_file_actions_adddup2(&actions, control,
                                                   STDIN_FILENO)) &&
        !(error = posix_spawn_file_actions_addopen(&actions, STDOUT_FILENO,
                                                   "/dev/null", O_WRONLY, 0)) &&
        !(error =
              posix_spawn_file_actions_adddup2(&actions, log, STDERR_FILENO))) {
        error = posix_spawn(&pid, WORKER, &actions, &attr, args, environment);
    }
    posix_spawn_file_actions_destroy(&actions);
    posix_spawnattr_destroy(&attr);
    if (error) {
        return -error;
    }
    xpc_transaction_begin();
    supervise(pid, lifetime);
    return pid;
}

// The installer binds this build to its console user. A probe never spawns a
// VM.
static int request(xpc_object_t message, uid_t uid, uid_t owner)
{
    struct stat console;
    if (uid != owner || uid < 501 || stat("/dev/console", &console) ||
        console.st_uid != uid) {
        return -EPERM;
    }
    struct passwd *account = getpwuid(uid);
    if (!account || !account->pw_gid) {
        return -EACCES;
    }
    if (xpc_dictionary_get_bool(message, "probe")) {
        return 1;
    }
    int control = stream(message, "control");
    int log = stream(message, "log");
    int lifetime = stream(message, "lifetime");
    mach_port_t bootstrap = xpc_dictionary_copy_mach_send(message, "bootstrap");
    int result = -EINVAL;
    if (MACH_PORT_VALID(bootstrap)) {
        if (control >= 0 && log >= 0 && lifetime >= 0) {
            result = start(message, uid, account->pw_gid, bootstrap, control,
                           log, lifetime);
        }
        mach_port_deallocate(mach_task_self(), bootstrap);
    }
    if (control >= 0) {
        close(control);
    }
    if (log >= 0) {
        close(log);
    }
    if (lifetime >= 0 && result <= 0) {
        close(lifetime);
    }
    return result;
}

// A bundle identifier alone is forgeable for ad hoc builds. Require the exact
// CodeDirectory hash of the GUI that shipped with this installation.
int main(int argc, char **argv)
{
    if (argc != 3 || strlen(argv[2]) != 40 ||
        strspn(argv[2], "0123456789abcdef") != 40) {
        return EINVAL;
    }
    uid_t owner = (uid_t)strtoul(argv[1], NULL, 10);
    char requirement[64];
    snprintf(requirement, sizeof(requirement), "cdhash H\"%s\"", argv[2]);
    if (geteuid() != 0) {
        return EPERM;
    }
    signal(SIGPIPE, SIG_IGN);
    dispatch_queue_t queue = dispatch_get_main_queue();
    static xpc_connection_t listener;
    listener = xpc_connection_create_mach_service(
        SERVICE, queue, XPC_CONNECTION_MACH_SERVICE_LISTENER);
    if (!listener || xpc_connection_set_peer_code_signing_requirement(
                         listener, requirement)) {
        return EACCES;
    }
    xpc_connection_set_event_handler(listener, ^(xpc_object_t peer) {
      if (xpc_get_type(peer) != XPC_TYPE_CONNECTION) {
          return;
      }
      xpc_connection_set_target_queue(peer, queue);
      xpc_connection_set_event_handler(peer, ^(xpc_object_t message) {
        if (xpc_get_type(message) != XPC_TYPE_DICTIONARY) {
            return;
        }
        xpc_object_t reply = xpc_dictionary_create_reply(message);
        if (reply) {
            xpc_connection_t client =
                xpc_dictionary_get_remote_connection(message);
            int result =
                request(message, xpc_connection_get_euid(client), owner);
            xpc_dictionary_set_int64(reply, "result", result);
            xpc_connection_send_message(client, reply);
        }
      });
      xpc_connection_activate(peer);
    });
    xpc_connection_activate(listener);
    dispatch_main();
}
