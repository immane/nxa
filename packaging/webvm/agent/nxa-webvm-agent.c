/*
 * nxa-webvm-agent: guest-side channels for the browser Linux demo.
 *
 * Modes:
 *   pty --channel /dev/hvc1 --mode tui|shell
 *       Owns a persistent PTY process across host ATTACH/DETACH and RESIZE.
 *       Output produced while detached is buffered (bounded) so switching
 *       views does not stop an in-flight command.
 *   web --channel /dev/hvc3
 *       Starts the loopback nxa server as the unprivileged nxa user, injects
 *       its per-boot bearer authority, and proxies multiplexed HTTP streams.
 *
 * Framing: 12-byte header (magic, type, status, stream/reserved, length BE),
 * then payload. All payloads stay <= 4000 bytes so a frame plus its header
 * fits the Linux virtio-console PAGE_SIZE receive buffer (including v86).
 */
#define _DEFAULT_SOURCE
#define _GNU_SOURCE

#include <arpa/inet.h>
#include <ctype.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <poll.h>
#include <signal.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/random.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <termios.h>
#include <time.h>
#include <unistd.h>

#define HEADER_BYTES 12
#define MAX_PAYLOAD 4000
#define MAX_PTY_INPUT_BYTES (128 * 1024)
#define MAX_PTY_OUTPUT_BYTES (64 * 1024)
#define MAX_REQUEST_BYTES (1024 * 1024)
#define MAX_WEB_STREAMS 8
#define MAX_GUEST_STREAMS 4
#define MAX_GUEST_REQUEST_BYTES (64 * 1024)
#define MAX_GUEST_RESPONSE_BYTES (1024 * 1024)
#define MAX_WORKSPACE_BYTES (16 * 1024 * 1024)
#define MAX_GUEST_PORTS 16
#define GUEST_PORTS_FILE "/etc/nxa-webvm/guest-ports"
#define MAX_BRIDGE_STREAMS 8
#define MAX_BRIDGE_META_BYTES (16 * 1024)
#define MAX_BRIDGE_BODY_BYTES (8 * 1024 * 1024)
#define PROVIDER_SOCKET_PATH "/run/nxa-webvm/provider.sock"
#define PROVIDER_READY_PATH "/run/nxa-webvm/provider.ready"
#define NXA_UID 1000
#define NXA_GID 1000

/* PTY frame types */
enum {
    PTY_ATTACH = 1,
    PTY_INPUT = 2,
    PTY_RESIZE = 3,
    PTY_DETACH = 4,
    PTY_RESTART = 5,
    PTY_READY = 0x81,
    PTY_OUTPUT = 0x82,
    PTY_EXIT = 0x83,
    PTY_ERROR = 0x84,
};

/* Web proxy frame types */
enum {
    WEB_OPEN = 1,
    WEB_REQUEST = 2,
    WEB_END = 3,
    WEB_CANCEL = 4,
    WEB_WORKSPACE_EXPORT = 5,
    WEB_WORKSPACE_IMPORT = 6,
    WEB_WORKSPACE_DATA = 7,
    WEB_WORKSPACE_END = 8,
    WEB_RESPONSE = 0x81,
    WEB_CLOSE = 0x82,
    WEB_ERROR = 0x83,
};

/* Provider bridge frame types (NXB1): local Rust <-> agent <-> browser Worker */
enum {
    BRIDGE_OPEN = 1,
    BRIDGE_META = 2,
    BRIDGE_BODY = 3,
    BRIDGE_END = 4,
    BRIDGE_CANCEL = 5,
    BRIDGE_HEAD = 0x81,
    BRIDGE_HEAD_META = 0x82,
    BRIDGE_DATA = 0x83,
    BRIDGE_CLOSE = 0x84,
    BRIDGE_ERROR = 0x85,
};

static const uint8_t PTY_MAGIC[4] = {'N', 'X', 'P', '1'};
static const uint8_t WEB_MAGIC[4] = {'N', 'X', 'W', '1'};
static const uint8_t BRIDGE_MAGIC[4] = {'N', 'X', 'B', '1'};

static uint64_t now_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000 + (uint64_t)ts.tv_nsec / 1000000;
}

static void put_be16(uint8_t *p, uint16_t value) {
    p[0] = (uint8_t)(value >> 8);
    p[1] = (uint8_t)value;
}

static void put_be32(uint8_t *p, uint32_t value) {
    p[0] = (uint8_t)(value >> 24);
    p[1] = (uint8_t)(value >> 16);
    p[2] = (uint8_t)(value >> 8);
    p[3] = (uint8_t)value;
}

static uint16_t get_be16(const uint8_t *p) {
    return (uint16_t)(((uint16_t)p[0] << 8) | p[1]);
}

static uint32_t get_be32(const uint8_t *p) {
    return ((uint32_t)p[0] << 24) | ((uint32_t)p[1] << 16) | ((uint32_t)p[2] << 8) | (uint32_t)p[3];
}

static int write_all(int fd, const void *data, size_t length) {
    const uint8_t *bytes = data;
    while (length > 0) {
        ssize_t written = write(fd, bytes, length);
        if (written > 0) {
            bytes += written;
            length -= (size_t)written;
            continue;
        }
        if (written < 0 && errno == EINTR) continue;
        if (written < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
            struct pollfd item = {.fd = fd, .events = POLLOUT};
            if (poll(&item, 1, 1000) <= 0) return -1;
            continue;
        }
        return -1;
    }
    return 0;
}

static int send_frame(int fd, const uint8_t magic[4], uint8_t type, uint8_t status,
                      uint16_t stream, const void *payload, uint32_t length) {
    if (length > MAX_PAYLOAD) return -1;
    uint8_t header[HEADER_BYTES];
    memcpy(header, magic, 4);
    header[4] = type;
    header[5] = status;
    put_be16(header + 6, stream);
    put_be32(header + 8, length);
    if (write_all(fd, header, sizeof(header)) != 0) return -1;
    return length == 0 ? 0 : write_all(fd, payload, length);
}

static int send_error_frame(int fd, const uint8_t magic[4], uint16_t stream, const char *message) {
    uint8_t type = memcmp(magic, WEB_MAGIC, 4) == 0 ? WEB_ERROR : PTY_ERROR;
    return send_frame(fd, magic, type, 0, stream, message, (uint32_t)strlen(message));
}

static int read_exact(int fd, void *output, size_t length) {
    uint8_t *bytes = output;
    while (length > 0) {
        ssize_t count = read(fd, bytes, length);
        if (count > 0) {
            bytes += count;
            length -= (size_t)count;
            continue;
        }
        if (count < 0 && errno == EINTR) continue;
        if (count < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
            struct pollfd item = {.fd = fd, .events = POLLIN};
            int ready = poll(&item, 1, 1000);
            if (ready <= 0) return -1;
            continue;
        }
        return -1;
    }
    return 0;
}

static int receive_frame(int fd, const uint8_t magic[4], uint8_t *type, uint8_t *status,
                         uint16_t *stream, uint8_t *payload, uint32_t *length) {
    uint8_t header[HEADER_BYTES];
    if (read_exact(fd, header, sizeof(header)) != 0) return -1;
    if (memcmp(header, magic, 4) != 0) return -1;
    *type = header[4];
    *status = header[5];
    *stream = get_be16(header + 6);
    *length = get_be32(header + 8);
    if (*length > MAX_PAYLOAD) return -1;
    if (*length > 0 && read_exact(fd, payload, *length) != 0) return -1;
    return 0;
}

static int configure_tty(int fd) {
    if (!isatty(fd)) return 0;
    struct termios attrs;
    if (tcgetattr(fd, &attrs) != 0) return -1;
    cfmakeraw(&attrs);
    attrs.c_cflag |= CLOCAL | CREAD;
    attrs.c_cc[VMIN] = 1;
    attrs.c_cc[VTIME] = 0;
    if (tcsetattr(fd, TCSANOW, &attrs) != 0) return -1;
    tcflush(fd, TCIOFLUSH);
    return 0;
}

static int open_channel(const char *path) {
    int fd = open(path, O_RDWR | O_NOCTTY | O_CLOEXEC);
    if (fd < 0) return -1;
    if (configure_tty(fd) != 0) {
        close(fd);
        return -1;
    }
    return fd;
}

static void write_marker(const char *path) {
    int fd = open(path, O_WRONLY | O_CREAT | O_TRUNC, 0644);
    if (fd >= 0) {
        write_all(fd, "ready\n", 6);
        close(fd);
    }
}

static void drop_to_nxa_user(void) {
    if (setgid(NXA_GID) != 0) _exit(126);
    if (setuid(NXA_UID) != 0) _exit(126);
}

/* rcS launches agents as shell background jobs, which historically leaves
 * SIGINT/SIGQUIT ignored across exec. Reset dispositions so PTY shells and the
 * server keep normal terminal signal behavior (Ctrl-C must reach jobs). */
static void reset_child_signals(void) {
    struct sigaction action;
    memset(&action, 0, sizeof(action));
    action.sa_handler = SIG_DFL;
    sigemptyset(&action.sa_mask);
    for (int sig = 1; sig < 32; sig++) {
        if (sig == SIGKILL || sig == SIGSTOP) continue;
        sigaction(sig, &action, NULL);
    }
    sigset_t mask;
    sigemptyset(&mask);
    sigprocmask(SIG_SETMASK, &mask, NULL);
}

static void set_sane_environment(const char *home) {
    setenv("HOME", home, 1);
    setenv("USER", "nxa", 1);
    setenv("LOGNAME", "nxa", 1);
    setenv("TERM", "xterm-256color", 1);
    setenv("PATH", "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin", 1);
    setenv("LANG", "C.UTF-8", 1);
    setenv("NXA_WEBVM_PROVIDER_SOCKET", PROVIDER_SOCKET_PATH, 1);
}

/* ------------------------------------------------------------ bounded rings */

typedef struct {
    uint8_t *data;
    size_t cap;
    size_t head;
    size_t len;
} byte_ring;

static int ring_init(byte_ring *ring, size_t cap) {
    ring->data = malloc(cap);
    if (!ring->data) return -1;
    ring->cap = cap;
    ring->head = 0;
    ring->len = 0;
    return 0;
}

static void ring_free(byte_ring *ring) {
    free(ring->data);
    memset(ring, 0, sizeof(*ring));
}

static void ring_clear(byte_ring *ring) {
    ring->head = 0;
    ring->len = 0;
}

static size_t ring_copy_out(const byte_ring *ring, uint8_t *output, size_t maximum) {
    size_t count = ring->len < maximum ? ring->len : maximum;
    if (count == 0) return 0;
    size_t first = ring->cap - ring->head;
    if (first > count) first = count;
    memcpy(output, ring->data + ring->head, first);
    if (count > first) memcpy(output + first, ring->data, count - first);
    return count;
}

static void ring_consume(byte_ring *ring, size_t count) {
    if (count >= ring->len) {
        ring_clear(ring);
        return;
    }
    ring->head = (ring->head + count) % ring->cap;
    ring->len -= count;
}

static void ring_append(byte_ring *ring, const uint8_t *data, size_t length) {
    if (length == 0) return;
    if (length >= ring->cap) {
        data += length - ring->cap;
        length = ring->cap;
        ring_clear(ring);
    } else if (ring->len + length > ring->cap) {
        ring_consume(ring, ring->len + length - ring->cap);
    }
    size_t tail = (ring->head + ring->len) % ring->cap;
    size_t first = ring->cap - tail;
    if (first > length) first = length;
    memcpy(ring->data + tail, data, first);
    if (length > first) memcpy(ring->data, data + first, length - first);
    ring->len += length;
}

/* ---------------------------------------------------------------- PTY agent */

typedef struct {
    int channel;
    pid_t child;
    int master;
    bool attached;
    bool exited;
    bool exit_sent;
    int exit_status;
    unsigned rows;
    unsigned cols;
    byte_ring output;
    uint8_t *input;
    size_t input_len;
    size_t input_cap;
    bool input_overflow;
} pty_agent;

static int spawn_pty_process(pty_agent *agent, bool tui) {
    int master = posix_openpt(O_RDWR | O_NOCTTY);
    if (master < 0) return -1;
    fcntl(master, F_SETFD, FD_CLOEXEC);
    int flags = fcntl(master, F_GETFL, 0);
    if (flags >= 0) fcntl(master, F_SETFL, flags | O_NONBLOCK);
    if (grantpt(master) != 0 || unlockpt(master) != 0) {
        close(master);
        return -1;
    }
    char *slave_name = ptsname(master);
    if (!slave_name) {
        close(master);
        return -1;
    }
    char slave_path[256];
    snprintf(slave_path, sizeof(slave_path), "%s", slave_name);
    struct winsize ws = {.ws_row = (unsigned short)agent->rows, .ws_col = (unsigned short)agent->cols};
    ioctl(master, TIOCSWINSZ, &ws);
    pid_t pid = fork();
    if (pid < 0) {
        close(master);
        return -1;
    }
    if (pid == 0) {
        close(agent->channel);
        close(master);
        reset_child_signals();
        setsid();
        int slave = open(slave_path, O_RDWR | O_NOCTTY);
        if (slave < 0) _exit(126);
        ioctl(slave, TIOCSCTTY, 0);
        ioctl(slave, TIOCSWINSZ, &ws);
        dup2(slave, STDIN_FILENO);
        dup2(slave, STDOUT_FILENO);
        dup2(slave, STDERR_FILENO);
        if (slave > STDERR_FILENO) close(slave);
        if (chdir("/workspace") != 0) _exit(126);
        set_sane_environment("/home/nxa");
        drop_to_nxa_user();
        if (tui) {
            execl("/usr/bin/nxa", "nxa", "tui", (char *)NULL);
        } else {
            execl("/bin/sh", "sh", "-l", (char *)NULL);
        }
        _exit(127);
    }
    agent->child = pid;
    agent->master = master;
    agent->exited = false;
    agent->exit_sent = false;
    agent->exit_status = 0;
    agent->input_len = 0;
    agent->input_overflow = false;
    return 0;
}

static void send_pty_ready(pty_agent *agent) {
    uint8_t payload[4];
    put_be16(payload, (uint16_t)agent->rows);
    put_be16(payload + 2, (uint16_t)agent->cols);
    send_frame(agent->channel, PTY_MAGIC, PTY_READY, 0, 0, payload, sizeof(payload));
}

static void send_pty_exit(pty_agent *agent) {
    uint8_t payload[4];
    put_be32(payload, (uint32_t)agent->exit_status);
    send_frame(agent->channel, PTY_MAGIC, PTY_EXIT, 0, 0, payload, sizeof(payload));
    agent->exit_sent = true;
}

static void poll_pty_child(pty_agent *agent) {
    if (agent->child <= 0 || agent->exited) return;
    int status = 0;
    pid_t result = waitpid(agent->child, &status, WNOHANG);
    if (result != agent->child) return;
    agent->exited = true;
    agent->input_len = 0;
    if (WIFEXITED(status)) agent->exit_status = WEXITSTATUS(status);
    else if (WIFSIGNALED(status)) agent->exit_status = 128 + WTERMSIG(status);
    else agent->exit_status = 1;
}

static int flush_pty_input(pty_agent *agent) {
    while (agent->input_len > 0 && agent->master >= 0 && !agent->exited) {
        ssize_t written = write(agent->master, agent->input, agent->input_len);
        if (written > 0) {
            memmove(agent->input, agent->input + (size_t)written, agent->input_len - (size_t)written);
            agent->input_len -= (size_t)written;
            continue;
        }
        if (written < 0 && errno == EINTR) continue;
        if (written < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) break;
        agent->input_len = 0;
        break;
    }
    if (agent->input_len == 0) agent->input_overflow = false;
    return 0;
}

static void drain_pty_master(pty_agent *agent) {
    if (agent->master < 0) return;
    uint8_t buffer[3800];
    for (int reads = 0; ; reads++) {
        ssize_t count = read(agent->master, buffer, sizeof(buffer));
        if (count > 0) {
            ring_append(&agent->output, buffer, (size_t)count);
            if (!agent->exited && reads >= 7) return;
            continue;
        }
        if (count < 0 && errno == EINTR) continue;
        if (count < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
            /* A background job can keep a slave descriptor open after the
             * managed shell exits. Once the child is reaped and buffered
             * output is drained, end the session instead of waiting forever. */
            if (agent->exited) {
                close(agent->master);
                agent->master = -1;
                agent->input_len = 0;
            }
            return;
        }
        /* EOF or EIO: all slave descriptors are closed. */
        close(agent->master);
        agent->master = -1;
        agent->input_len = 0;
        return;
    }
}

static int flush_pty_output(pty_agent *agent) {
    uint8_t chunk[3800];
    while (agent->attached && agent->output.len > 0) {
        size_t count = ring_copy_out(&agent->output, chunk, sizeof(chunk));
        if (send_frame(agent->channel, PTY_MAGIC, PTY_OUTPUT, 0, 0, chunk, (uint32_t)count) != 0) {
            return -1;
        }
        ring_consume(&agent->output, count);
    }
    return 0;
}

static int run_pty_agent(const char *channel_path, const char *mode) {
    bool tui = strcmp(mode, "tui") == 0;
    pty_agent agent = {
        .channel = open_channel(channel_path),
        .rows = 24,
        .cols = 80,
        .master = -1,
    };
    if (agent.channel < 0) {
        fprintf(stderr, "nxa-webvm-agent: cannot open %s: %s\n", channel_path, strerror(errno));
        return 1;
    }
    if (ring_init(&agent.output, MAX_PTY_OUTPUT_BYTES) != 0) {
        close(agent.channel);
        return 1;
    }
    agent.input = malloc(MAX_PTY_INPUT_BYTES);
    if (!agent.input) {
        ring_free(&agent.output);
        close(agent.channel);
        return 1;
    }
    agent.input_cap = MAX_PTY_INPUT_BYTES;
    if (spawn_pty_process(&agent, tui) != 0) {
        fprintf(stderr, "nxa-webvm-agent: cannot start %s pty: %s\n", mode, strerror(errno));
        free(agent.input);
        ring_free(&agent.output);
        close(agent.channel);
        return 1;
    }
    write_marker(tui ? "/run/nxa-webvm-tui.ready" : "/run/nxa-webvm-shell.ready");
    uint8_t payload[MAX_PAYLOAD];
    int result = 0;
    for (;;) {
        struct pollfd fds[2];
        nfds_t count = 0;
        fds[count++] = (struct pollfd){.fd = agent.channel, .events = POLLIN};
        int master_index = -1;
        if (agent.master >= 0) {
            short events = POLLIN;
            if (agent.input_len > 0 && !agent.exited) events |= POLLOUT;
            master_index = (int)count;
            fds[count++] = (struct pollfd){.fd = agent.master, .events = events};
        }
        int ready = poll(fds, count, 50);
        if (ready < 0 && errno != EINTR) {
            result = 1;
            break;
        }

        if (fds[0].revents & (POLLHUP | POLLERR | POLLNVAL)) break;
        if (fds[0].revents & POLLIN) {
            uint8_t type, status;
            uint16_t stream;
            uint32_t length = 0;
            if (receive_frame(agent.channel, PTY_MAGIC, &type, &status, &stream, payload, &length) != 0) {
                break;
            }
            if (type == PTY_ATTACH) {
                agent.attached = true;
                send_pty_ready(&agent);
                if (flush_pty_output(&agent) != 0) break;
                if (agent.exited && agent.master < 0 && agent.output.len == 0 && !agent.exit_sent) {
                    send_pty_exit(&agent);
                }
            } else if (type == PTY_INPUT) {
                if (length > 0 && !agent.exited && agent.master >= 0) {
                    if (length <= agent.input_cap - agent.input_len) {
                        memcpy(agent.input + agent.input_len, payload, length);
                        agent.input_len += length;
                    } else if (!agent.input_overflow) {
                        send_error_frame(agent.channel, PTY_MAGIC, 0, "input queue full");
                        agent.input_overflow = true;
                    }
                }
            } else if (type == PTY_RESIZE && length == 4) {
                agent.rows = get_be16(payload);
                agent.cols = get_be16(payload + 2);
                if (agent.rows == 0) agent.rows = 24;
                if (agent.cols == 0) agent.cols = 80;
                if (agent.master >= 0) {
                    struct winsize ws = {
                        .ws_row = (unsigned short)agent.rows,
                        .ws_col = (unsigned short)agent.cols,
                    };
                    ioctl(agent.master, TIOCSWINSZ, &ws);
                }
            } else if (type == PTY_DETACH) {
                agent.attached = false;
            } else if (type == PTY_RESTART) {
                if (agent.exited) {
                    if (agent.master >= 0) {
                        close(agent.master);
                        agent.master = -1;
                    }
                    ring_clear(&agent.output);
                    agent.input_len = 0;
                    agent.input_overflow = false;
                    agent.exit_sent = false;
                    if (spawn_pty_process(&agent, tui) != 0) {
                        agent.exit_sent = true;
                        send_error_frame(agent.channel, PTY_MAGIC, 0, "restart failed");
                    } else if (agent.attached) {
                        send_pty_ready(&agent);
                    }
                }
            }
        }

        if (master_index >= 0) {
            short revents = fds[master_index].revents;
            if (revents & (POLLIN | POLLHUP | POLLERR)) drain_pty_master(&agent);
            if (revents & POLLOUT) flush_pty_input(&agent);
        }
        flush_pty_input(&agent);
        poll_pty_child(&agent);
        if (agent.exited && agent.master >= 0) drain_pty_master(&agent);
        if (agent.attached) {
            if (flush_pty_output(&agent) != 0) break;
            if (agent.exited && agent.master < 0 && agent.output.len == 0 && !agent.exit_sent) {
                send_pty_exit(&agent);
            }
        }
    }
    if (agent.master >= 0) close(agent.master);
    free(agent.input);
    ring_free(&agent.output);
    close(agent.channel);
    return result;
}

/* ---------------------------------------------------------------- Web proxy */

typedef struct {
    bool used;
    uint16_t id;
    uint16_t port;
    bool guest_port;
    int sock;
    size_t response_bytes;
    uint8_t *request;
    size_t request_len;
    size_t request_cap;
} web_stream;

typedef struct {
    bool active;
    bool importing;
    uint16_t id;
    int fd;
    pid_t pid;
    size_t bytes;
    char temp_path[128];
} workspace_transfer;

static int wait_child_quiet(pid_t pid) {
    int status = 0;
    while (waitpid(pid, &status, 0) < 0) {
        if (errno != EINTR) return -1;
    }
    if (WIFEXITED(status)) return WEXITSTATUS(status);
    if (WIFSIGNALED(status)) return 128 + WTERMSIG(status);
    return 1;
}

static void workspace_reset(workspace_transfer *transfer) {
    if (transfer->fd >= 0) {
        close(transfer->fd);
        transfer->fd = -1;
    }
    if (transfer->pid > 0) {
        int status = 0;
        if (waitpid(transfer->pid, &status, WNOHANG) == 0) {
            kill(transfer->pid, SIGTERM);
            for (int i = 0; i < 20; i++) {
                if (waitpid(transfer->pid, &status, WNOHANG) == transfer->pid) {
                    transfer->pid = -1;
                    break;
                }
                usleep(10000);
            }
            if (transfer->pid > 0) {
                kill(transfer->pid, SIGKILL);
                wait_child_quiet(transfer->pid);
            }
        }
        transfer->pid = -1;
    }
    if (transfer->temp_path[0] != '\0') {
        unlink(transfer->temp_path);
        transfer->temp_path[0] = '\0';
    }
    transfer->active = false;
    transfer->importing = false;
    transfer->id = 0;
    transfer->bytes = 0;
}

static int workspace_start_export(workspace_transfer *transfer, uint16_t id) {
    int pipefd[2];
    if (pipe(pipefd) != 0) return -1;
    pid_t pid = fork();
    if (pid < 0) {
        close(pipefd[0]);
        close(pipefd[1]);
        return -1;
    }
    if (pid == 0) {
        close(pipefd[0]);
        reset_child_signals();
        if (dup2(pipefd[1], STDOUT_FILENO) < 0) _exit(126);
        close(pipefd[1]);
        int devnull = open("/dev/null", O_RDWR);
        if (devnull >= 0) {
            dup2(devnull, STDIN_FILENO);
            dup2(devnull, STDERR_FILENO);
            if (devnull > STDERR_FILENO) close(devnull);
        }
        set_sane_environment("/home/nxa");
        execl("/bin/tar", "tar", "-C", "/workspace", "-cf", "-", ".", (char *)NULL);
        _exit(127);
    }
    close(pipefd[1]);
    int flags = fcntl(pipefd[0], F_GETFL, 0);
    if (flags >= 0) fcntl(pipefd[0], F_SETFL, flags | O_NONBLOCK);
    memset(transfer, 0, sizeof(*transfer));
    transfer->active = true;
    transfer->importing = false;
    transfer->id = id;
    transfer->fd = pipefd[0];
    transfer->pid = pid;
    return 0;
}

static int workspace_start_import(workspace_transfer *transfer, uint16_t id) {
    char path[128];
    snprintf(path, sizeof(path), "/run/nxa-webvm/workspace-%u.tar", (unsigned)id);
    int fd = open(path, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0600);
    if (fd < 0) return -1;
    memset(transfer, 0, sizeof(*transfer));
    transfer->active = true;
    transfer->importing = true;
    transfer->id = id;
    transfer->fd = fd;
    transfer->pid = -1;
    snprintf(transfer->temp_path, sizeof(transfer->temp_path), "%s", path);
    return 0;
}

static int workspace_extract_archive(workspace_transfer *transfer) {
    if (transfer->fd >= 0) {
        close(transfer->fd);
        transfer->fd = -1;
    }
    pid_t pid = fork();
    if (pid < 0) return -1;
    if (pid == 0) {
        reset_child_signals();
        int devnull = open("/dev/null", O_RDWR);
        if (devnull >= 0) {
            dup2(devnull, STDIN_FILENO);
            dup2(devnull, STDOUT_FILENO);
            dup2(devnull, STDERR_FILENO);
            if (devnull > STDERR_FILENO) close(devnull);
        }
        set_sane_environment("/home/nxa");
        execl("/bin/tar", "tar", "-C", "/workspace", "-xf", transfer->temp_path, (char *)NULL);
        _exit(127);
    }
    int code = wait_child_quiet(pid);
    if (code != 0) return code;
    pid = fork();
    if (pid < 0) return -1;
    if (pid == 0) {
        reset_child_signals();
        int devnull = open("/dev/null", O_RDWR);
        if (devnull >= 0) {
            dup2(devnull, STDIN_FILENO);
            dup2(devnull, STDOUT_FILENO);
            dup2(devnull, STDERR_FILENO);
            if (devnull > STDERR_FILENO) close(devnull);
        }
        set_sane_environment("/home/nxa");
        execl("/bin/chown", "chown", "-R", "1000:1000", "/workspace", (char *)NULL);
        _exit(127);
    }
    return wait_child_quiet(pid) == 0 ? 0 : -1;
}

typedef struct {
    uint16_t ports[MAX_GUEST_PORTS];
    size_t count;
} guest_port_allowlist;

static void free_stream(web_stream *stream) {
    if (stream->sock >= 0) close(stream->sock);
    free(stream->request);
    memset(stream, 0, sizeof(*stream));
    stream->sock = -1;
}

static web_stream *find_stream(web_stream streams[MAX_WEB_STREAMS], uint16_t id) {
    for (size_t i = 0; i < MAX_WEB_STREAMS; i++) {
        if (streams[i].used && streams[i].id == id) return &streams[i];
    }
    return NULL;
}

static size_t guest_stream_count(const web_stream streams[MAX_WEB_STREAMS]) {
    size_t active = 0;
    for (size_t i = 0; i < MAX_WEB_STREAMS; i++) {
        if (streams[i].used && streams[i].guest_port) active++;
    }
    return active;
}

static bool guest_port_allowed(const guest_port_allowlist *allowed, uint16_t port) {
    for (size_t i = 0; i < allowed->count; i++) {
        if (allowed->ports[i] == port) return true;
    }
    return false;
}

static int load_guest_ports(const char *path, guest_port_allowlist *allowed) {
    memset(allowed, 0, sizeof(*allowed));
    FILE *file = fopen(path, "r");
    if (!file) return errno == ENOENT ? 0 : -1;
    char line[256];
    while (fgets(line, sizeof(line), file)) {
        char *cursor = line;
        while (*cursor && isspace((unsigned char)*cursor)) cursor++;
        if (*cursor == '\0' || *cursor == '#') continue;
        errno = 0;
        char *end = NULL;
        unsigned long value = strtoul(cursor, &end, 10);
        if (errno != 0 || end == cursor || value == 0 || value > 65535) {
            fclose(file);
            return -1;
        }
        while (*end && isspace((unsigned char)*end)) end++;
        if (*end != '\0' && *end != '#') {
            fclose(file);
            return -1;
        }
        if (guest_port_allowed(allowed, (uint16_t)value)) continue;
        if (allowed->count >= MAX_GUEST_PORTS) {
            fclose(file);
            return -1;
        }
        allowed->ports[allowed->count++] = (uint16_t)value;
    }
    fclose(file);
    return 0;
}

static int hex_token(char output[65]) {
    uint8_t bytes[32];
    size_t offset = 0;
    while (offset < sizeof(bytes)) {
        ssize_t got = getrandom(bytes + offset, sizeof(bytes) - offset, 0);
        if (got > 0) {
            offset += (size_t)got;
            continue;
        }
        if (got < 0 && errno == EINTR) continue;
        break;
    }
    if (offset < sizeof(bytes)) {
        int fd = open("/dev/urandom", O_RDONLY | O_CLOEXEC);
        if (fd < 0) return -1;
        while (offset < sizeof(bytes)) {
            ssize_t n = read(fd, bytes + offset, sizeof(bytes) - offset);
            if (n > 0) {
                offset += (size_t)n;
                continue;
            }
            if (n < 0 && errno == EINTR) continue;
            close(fd);
            return -1;
        }
        close(fd);
    }
    static const char hex[] = "0123456789abcdef";
    for (size_t i = 0; i < sizeof(bytes); i++) {
        output[i * 2] = hex[bytes[i] >> 4];
        output[i * 2 + 1] = hex[bytes[i] & 15];
    }
    output[64] = '\0';
    return 0;
}

static pid_t spawn_server(const char token[65], uint16_t *port, int *log_fd) {
    *port = 0;
    *log_fd = -1;
    int pipefd[2];
    if (pipe(pipefd) != 0) return -1;
    pid_t pid = fork();
    if (pid < 0) {
        close(pipefd[0]);
        close(pipefd[1]);
        return -1;
    }
    if (pid == 0) {
        close(pipefd[0]);
        reset_child_signals();
        int devnull = open("/dev/null", O_RDONLY | O_CLOEXEC);
        if (devnull >= 0) {
            dup2(devnull, STDIN_FILENO);
            close(devnull);
        }
        dup2(pipefd[1], STDOUT_FILENO);
        dup2(pipefd[1], STDERR_FILENO);
        close(pipefd[1]);
        set_sane_environment("/home/nxa");
        setenv("NXA_WEBVM_SERVER_TOKEN", token, 1);
        /* Optional guest-local provider environment (fixture or user setup). */
        FILE *env_file = fopen("/etc/nxa-webvm/server.env", "r");
        if (env_file) {
            char line[512];
            while (fgets(line, sizeof(line), env_file)) {
                size_t length = strlen(line);
                while (length > 0 && (line[length - 1] == '\n' || line[length - 1] == '\r')) line[--length] = '\0';
                if (length == 0 || line[0] == '#') continue;
                char *equals = strchr(line, '=');
                if (!equals) continue;
                *equals = '\0';
                if (strcmp(line, "NXA_WEBVM_SERVER_TOKEN") != 0) setenv(line, equals + 1, 1);
            }
            fclose(env_file);
        }
        setenv("NXA_WEBVM_SERVER_TOKEN", token, 1);
        if (chdir("/workspace") != 0) _exit(126);
        drop_to_nxa_user();
        execl("/usr/bin/nxa", "nxa", "server", "--port", "0", "--tools", "real",
              "--session-store", "/home/nxa/.local/state/nxa/sessions",
              "--tools-root", "/workspace", "--auth-token-env", "NXA_WEBVM_SERVER_TOKEN",
              (char *)NULL);
        _exit(127);
    }
    close(pipefd[1]);
    *log_fd = pipefd[0];
    int flags = fcntl(*log_fd, F_GETFL, 0);
    if (flags >= 0) fcntl(*log_fd, F_SETFL, flags | O_NONBLOCK);
    char buffer[8192];
    size_t used = 0;
    uint64_t deadline = now_ms() + 15000;
    bool reaped = false;
    while (now_ms() < deadline) {
        struct pollfd item = {.fd = *log_fd, .events = POLLIN};
        int ready = poll(&item, 1, 100);
        if (ready > 0 && (item.revents & POLLIN)) {
            ssize_t count = read(*log_fd, buffer + used, sizeof(buffer) - 1 - used);
            if (count > 0) {
                used += (size_t)count;
                buffer[used] = '\0';
                char *marker = strstr(buffer, "127.0.0.1:");
                if (marker) {
                    unsigned parsed = 0;
                    if (sscanf(marker, "127.0.0.1:%u", &parsed) == 1 && parsed > 0 && parsed <= 65535) {
                        *port = (uint16_t)parsed;
                        break;
                    }
                }
                if (used > sizeof(buffer) - 2048) {
                    memmove(buffer, buffer + used - 1024, 1024);
                    used = 1024;
                }
            } else if (count == 0) {
                reaped = waitpid(pid, NULL, WNOHANG) == pid;
                break;
            }
        }
        int status = 0;
        if (waitpid(pid, &status, WNOHANG) == pid) {
            reaped = true;
            break;
        }
    }
    if (*port == 0) {
        if (!reaped) {
            kill(pid, SIGTERM);
            for (int i = 0; i < 20; i++) {
                if (waitpid(pid, NULL, WNOHANG) == pid) break;
                usleep(10000);
            }
        }
        close(*log_fd);
        *log_fd = -1;
        return -1;
    }
    return pid;
}

static bool header_name_char(unsigned char value) {
    return isalnum(value) || (value != '\0' && strchr("!#$%&'*+-.^_`|~", value) != NULL);
}

static bool guest_method_allowed(const uint8_t *method, size_t length) {
    return (length == 3 && memcmp(method, "GET", 3) == 0)
        || (length == 4 && (memcmp(method, "HEAD", 4) == 0 || memcmp(method, "POST", 4) == 0));
}

static uint8_t *build_proxy_request(const web_stream *stream, uint16_t nxa_port, const char token[65],
                                    size_t *output_length, const char **error_message) {
    const uint8_t *data = stream->request;
    size_t length = stream->request_len;
    *error_message = "invalid HTTP request";
    size_t separator = 0;
    bool found_separator = false;
    for (size_t i = 0; i + 3 < length; i++) {
        if (data[i] == '\r' && data[i + 1] == '\n' && data[i + 2] == '\r' && data[i + 3] == '\n') {
            separator = i;
            found_separator = true;
            break;
        }
    }
    if (!found_separator) return NULL;
    size_t head_length = separator;
    size_t body_offset = head_length + 4;

    /* Validate the request line: METHOD SP origin-form-target SP HTTP/1.1. */
    size_t line_end = 0;
    while (line_end < head_length
           && !(line_end + 1 < head_length && data[line_end] == '\r' && data[line_end + 1] == '\n')) {
        line_end++;
    }
    size_t method_end = 0;
    while (method_end < line_end && data[method_end] != ' ') method_end++;
    if (method_end == 0 || method_end >= 16 || method_end == line_end) return NULL;
    for (size_t i = 0; i < method_end; i++) {
        if (data[i] < 'A' || data[i] > 'Z') return NULL;
    }
    if (stream->guest_port && !guest_method_allowed(data, method_end)) {
        *error_message = "method not allowed";
        return NULL;
    }
    size_t target_start = method_end + 1;
    size_t target_end = target_start;
    while (target_end < line_end && data[target_end] != ' ') target_end++;
    if (target_end == target_start || target_end == line_end) return NULL;
    if (data[target_start] != '/') return NULL;
    size_t target_length = target_end - target_start;
    if (target_length > 4096) return NULL;
    for (size_t i = target_start; i < target_end; i++) {
        if (data[i] <= 0x20 || data[i] == 0x7f) return NULL;
    }
    size_t version_start = target_end + 1;
    if (line_end - version_start != 8 || memcmp(data + version_start, "HTTP/1.1", 8) != 0) return NULL;

    size_t capacity = length + 512 + 128;
    uint8_t *out = malloc(capacity);
    if (!out) return NULL;
    size_t used = 0;
    memcpy(out + used, data, line_end);
    used += line_end;
    out[used++] = '\r';
    out[used++] = '\n';
    char extra[160];
    int extra_length;
    if (stream->guest_port) {
        extra_length = snprintf(extra, sizeof(extra),
            "Host: 127.0.0.1:%u\r\nConnection: close\r\n", stream->port);
    } else {
        extra_length = snprintf(extra, sizeof(extra),
            "Host: 127.0.0.1:%u\r\nAuthorization: Bearer %s\r\nConnection: close\r\n",
            nxa_port, token);
    }
    if (extra_length < 0 || used + (size_t)extra_length >= capacity) {
        free(out);
        return NULL;
    }
    memcpy(out + used, extra, (size_t)extra_length);
    used += (size_t)extra_length;

    size_t position = line_end + 2;
    while (position < head_length) {
        size_t end = position;
        while (end < head_length
               && !(end + 1 < head_length && data[end] == '\r' && data[end + 1] == '\n')) {
            end++;
        }
        size_t line_length = end - position;
        if (line_length == 0) {
            free(out);
            return NULL;
        }
        const uint8_t *line = data + position;
        const uint8_t *colon = memchr(line, ':', line_length);
        if (!colon || colon == line) {
            free(out);
            return NULL;
        }
        size_t name_length = (size_t)(colon - line);
        if (name_length >= 64) {
            free(out);
            return NULL;
        }
        char name[64];
        for (size_t i = 0; i < name_length; i++) {
            if (!header_name_char(line[i])) {
                free(out);
                return NULL;
            }
            name[i] = (char)tolower(line[i]);
        }
        name[name_length] = '\0';
        for (const uint8_t *value = colon + 1; value < line + line_length; value++) {
            if (*value == '\0' || *value == '\r' || *value == '\n') {
                free(out);
                return NULL;
            }
        }
        if (strcmp(name, "transfer-encoding") == 0 || strcmp(name, "upgrade") == 0) {
            free(out);
            return NULL;
        }
        bool skip = strcmp(name, "host") == 0 || strcmp(name, "connection") == 0
            || strcmp(name, "proxy-connection") == 0 || strcmp(name, "keep-alive") == 0
            || strcmp(name, "proxy-authorization") == 0;
        if (!stream->guest_port && strcmp(name, "authorization") == 0) skip = true;
        if (!skip) {
            if (used + line_length + 2 > capacity) {
                free(out);
                return NULL;
            }
            memcpy(out + used, line, line_length);
            used += line_length;
            out[used++] = '\r';
            out[used++] = '\n';
        }
        position = end + 2;
    }
    out[used++] = '\r';
    out[used++] = '\n';
    size_t body_length = length - body_offset;
    if (used + body_length > capacity) {
        free(out);
        return NULL;
    }
    if (body_length > 0) memcpy(out + used, data + body_offset, body_length);
    used += body_length;
    *output_length = used;
    return out;
}

static int connect_local(uint16_t port) {
    int fd = socket(AF_INET, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (fd < 0) return -1;
    struct sockaddr_in address = {
        .sin_family = AF_INET,
        .sin_port = htons(port),
        .sin_addr.s_addr = htonl(INADDR_LOOPBACK),
    };
    if (connect(fd, (struct sockaddr *)&address, sizeof(address)) != 0) {
        close(fd);
        return -1;
    }
    int flags = fcntl(fd, F_GETFL, 0);
    if (flags >= 0) fcntl(fd, F_SETFL, flags | O_NONBLOCK);
    return fd;
}

static void stop_server(pid_t server) {
    if (server <= 0) return;
    kill(server, SIGTERM);
    for (int i = 0; i < 20; i++) {
        if (waitpid(server, NULL, WNOHANG) == server) return;
        usleep(10000);
    }
    kill(server, SIGKILL);
    waitpid(server, NULL, 0);
}

static int run_web_agent(const char *channel_path) {
    guest_port_allowlist allowed;
    if (load_guest_ports(GUEST_PORTS_FILE, &allowed) != 0) {
        fprintf(stderr, "nxa-webvm-agent: cannot parse %s\n", GUEST_PORTS_FILE);
        return 1;
    }
    char token[65];
    if (hex_token(token) != 0) {
        fprintf(stderr, "nxa-webvm-agent: cannot generate token\n");
        return 1;
    }
    uint16_t port = 0;
    int log_fd = -1;
    pid_t server = spawn_server(token, &port, &log_fd);
    if (server <= 0 || port == 0) {
        fprintf(stderr, "nxa-webvm-agent: nxa server did not become ready\n");
        return 1;
    }
    int channel = open_channel(channel_path);
    if (channel < 0) {
        fprintf(stderr, "nxa-webvm-agent: cannot open %s: %s\n", channel_path, strerror(errno));
        if (log_fd >= 0) close(log_fd);
        stop_server(server);
        return 1;
    }
    write_marker("/run/nxa-webvm-web.ready");
    web_stream streams[MAX_WEB_STREAMS];
    for (size_t i = 0; i < MAX_WEB_STREAMS; i++) {
        memset(&streams[i], 0, sizeof(streams[i]));
        streams[i].sock = -1;
    }
    workspace_transfer workspace = {.fd = -1, .pid = -1};
    uint8_t payload[MAX_PAYLOAD];
    bool channel_ok = true;
    while (channel_ok) {
        struct pollfd fds[2 + MAX_WEB_STREAMS + 1];
        nfds_t count = 0;
        fds[count++] = (struct pollfd){.fd = channel, .events = POLLIN};
        int log_index = -1;
        if (log_fd >= 0) {
            log_index = (int)count;
            fds[count++] = (struct pollfd){.fd = log_fd, .events = POLLIN};
        }
        size_t stream_index[MAX_WEB_STREAMS];
        size_t active = 0;
        for (size_t i = 0; i < MAX_WEB_STREAMS; i++) {
            if (streams[i].used && streams[i].sock >= 0) {
                stream_index[active] = i;
                fds[count++] = (struct pollfd){.fd = streams[i].sock, .events = POLLIN};
                active++;
            }
        }
        int workspace_index = -1;
        if (workspace.active && !workspace.importing && workspace.fd >= 0) {
            workspace_index = (int)count;
            fds[count++] = (struct pollfd){.fd = workspace.fd, .events = POLLIN | POLLHUP | POLLERR};
        }
        nfds_t base = (nfds_t)(1 + (log_index >= 0 ? 1 : 0));
        int ready = poll(fds, count, 100);
        if (ready < 0 && errno != EINTR) break;

        /* Drain server logs to keep the child from blocking. If the server
         * exits, fail open streams explicitly instead of spinning on EOF. */
        if (log_index >= 0 && (fds[log_index].revents & (POLLIN | POLLHUP | POLLERR))) {
            bool stopped = false;
            for (;;) {
                char buffer[4096];
                ssize_t got = read(log_fd, buffer, sizeof(buffer));
                if (got > 0) continue;
                if (got < 0 && errno == EINTR) continue;
                if (got < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) break;
                stopped = true;
                break;
            }
            if (stopped) {
                close(log_fd);
                log_fd = -1;
                stop_server(server);
                server = -1;
                for (size_t i = 0; i < MAX_WEB_STREAMS; i++) {
                    if (!streams[i].used) continue;
                    send_error_frame(channel, WEB_MAGIC, streams[i].id, "local nxa server stopped");
                    free_stream(&streams[i]);
                }
                active = 0;
            }
        }
        if (fds[0].revents & (POLLHUP | POLLERR | POLLNVAL)) break;
        if (fds[0].revents & POLLIN) {
            uint8_t type, status;
            uint16_t stream_id;
            uint32_t length = 0;
            if (receive_frame(channel, WEB_MAGIC, &type, &status, &stream_id, payload, &length) != 0) {
                break;
            }
            if (type == WEB_OPEN) {
                if (find_stream(streams, stream_id)) {
                    send_error_frame(channel, WEB_MAGIC, stream_id, "duplicate stream");
                } else if (length != 0 && length != 2) {
                    send_error_frame(channel, WEB_MAGIC, stream_id, "invalid open frame");
                } else {
                    bool guest_port = false;
                    uint16_t requested_port = 0;
                    const char *open_error = NULL;
                    if (length == 2) {
                        requested_port = get_be16(payload);
                        if (requested_port == 0 || requested_port == port) {
                            open_error = "guest port is reserved";
                        } else if (!guest_port_allowed(&allowed, requested_port)) {
                            open_error = "guest port not allowed";
                        } else if (guest_stream_count(streams) >= MAX_GUEST_STREAMS) {
                            open_error = "too many guest streams";
                        } else {
                            guest_port = true;
                        }
                    }
                    web_stream *target = NULL;
                    if (!open_error) {
                        for (size_t i = 0; i < MAX_WEB_STREAMS; i++) {
                            if (!streams[i].used) {
                                target = &streams[i];
                                break;
                            }
                        }
                        if (!target) open_error = "too many streams";
                    }
                    if (open_error) {
                        send_error_frame(channel, WEB_MAGIC, stream_id, open_error);
                    } else {
                        memset(target, 0, sizeof(*target));
                        target->used = true;
                        target->id = stream_id;
                        target->guest_port = guest_port;
                        target->port = guest_port ? requested_port : port;
                        target->sock = -1;
                    }
                }
            } else if (type == WEB_REQUEST) {
                web_stream *target = find_stream(streams, stream_id);
                if (target && target->sock < 0) {
                    size_t request_limit = target->guest_port ? MAX_GUEST_REQUEST_BYTES : MAX_REQUEST_BYTES;
                    if (length > request_limit || target->request_len > request_limit - length) {
                        send_error_frame(channel, WEB_MAGIC, stream_id, "request too large");
                        free_stream(target);
                    } else {
                        if (target->request_len + length > target->request_cap) {
                            size_t new_cap = target->request_cap ? target->request_cap * 2 : 4096;
                            while (new_cap < target->request_len + length) new_cap *= 2;
                            if (new_cap > request_limit) new_cap = request_limit;
                            uint8_t *grown = realloc(target->request, new_cap);
                            if (!grown) {
                                send_error_frame(channel, WEB_MAGIC, stream_id, "out of memory");
                                free_stream(target);
                                target = NULL;
                            } else {
                                target->request = grown;
                                target->request_cap = new_cap;
                            }
                        }
                        if (target) {
                            memcpy(target->request + target->request_len, payload, length);
                            target->request_len += length;
                        }
                    }
                }
            } else if (type == WEB_END) {
                web_stream *target = find_stream(streams, stream_id);
                if (target && target->sock < 0) {
                    size_t proxy_length = 0;
                    const char *request_error = NULL;
                    uint8_t *proxy = build_proxy_request(target, port, token, &proxy_length, &request_error);
                    if (!proxy) {
                        send_error_frame(channel, WEB_MAGIC, stream_id, request_error ? request_error : "invalid HTTP request");
                        free_stream(target);
                    } else {
                        int sock = connect_local(target->port);
                        if (sock < 0) {
                            free(proxy);
                            send_error_frame(channel, WEB_MAGIC, stream_id,
                                target->guest_port ? "cannot reach guest port" : "cannot reach local nxa server");
                            free_stream(target);
                        } else if (write_all(sock, proxy, proxy_length) != 0) {
                            free(proxy);
                            close(sock);
                            send_error_frame(channel, WEB_MAGIC, stream_id, "request write failed");
                            free_stream(target);
                        } else {
                            free(proxy);
                            target->sock = sock;
                        }
                    }
                }
            } else if (type == WEB_WORKSPACE_EXPORT) {
                if (workspace.active) {
                    send_error_frame(channel, WEB_MAGIC, stream_id, "workspace transfer active");
                } else if (length != 0) {
                    send_error_frame(channel, WEB_MAGIC, stream_id, "invalid workspace export frame");
                } else if (workspace_start_export(&workspace, stream_id) != 0) {
                    send_error_frame(channel, WEB_MAGIC, stream_id, "workspace export failed");
                }
            } else if (type == WEB_WORKSPACE_IMPORT) {
                if (workspace.active) {
                    send_error_frame(channel, WEB_MAGIC, stream_id, "workspace transfer active");
                } else if (length != 0) {
                    send_error_frame(channel, WEB_MAGIC, stream_id, "invalid workspace import frame");
                } else if (workspace_start_import(&workspace, stream_id) != 0) {
                    send_error_frame(channel, WEB_MAGIC, stream_id, "workspace import failed");
                }
            } else if (type == WEB_WORKSPACE_DATA) {
                if (!workspace.active || !workspace.importing || workspace.id != stream_id) {
                    send_error_frame(channel, WEB_MAGIC, stream_id, "workspace import is not active");
                } else if (length > MAX_WORKSPACE_BYTES - workspace.bytes) {
                    send_error_frame(channel, WEB_MAGIC, stream_id, "workspace archive too large");
                    workspace_reset(&workspace);
                } else if (length > 0 && write_all(workspace.fd, payload, length) != 0) {
                    send_error_frame(channel, WEB_MAGIC, stream_id, "workspace import write failed");
                    workspace_reset(&workspace);
                } else {
                    workspace.bytes += length;
                }
            } else if (type == WEB_WORKSPACE_END) {
                if (!workspace.active || !workspace.importing || workspace.id != stream_id || length != 0) {
                    send_error_frame(channel, WEB_MAGIC, stream_id, "workspace import is not active");
                } else {
                    int result = workspace_extract_archive(&workspace);
                    workspace_reset(&workspace);
                    if (result == 0) {
                        if (send_frame(channel, WEB_MAGIC, WEB_CLOSE, 0, stream_id, NULL, 0) != 0) {
                            channel_ok = false;
                        }
                    } else {
                        send_error_frame(channel, WEB_MAGIC, stream_id, "workspace import failed");
                    }
                }
            } else if (type == WEB_CANCEL) {
                web_stream *target = find_stream(streams, stream_id);
                if (target) {
                    if (send_frame(channel, WEB_MAGIC, WEB_CLOSE, 1, stream_id, NULL, 0) != 0) {
                        channel_ok = false;
                    }
                    free_stream(target);
                }
                if (workspace.active && workspace.id == stream_id) {
                    workspace_reset(&workspace);
                    if (send_frame(channel, WEB_MAGIC, WEB_CLOSE, 1, stream_id, NULL, 0) != 0) {
                        channel_ok = false;
                    }
                }
            }
        }

        for (size_t i = 0; i < active && channel_ok; i++) {
            size_t index = stream_index[i];
            struct pollfd *item = &fds[base + i];
            if (!streams[index].used || streams[index].sock < 0) continue;
            if (item->revents & (POLLIN | POLLHUP | POLLERR)) {
                uint8_t buffer[3800];
                ssize_t got = read(streams[index].sock, buffer, sizeof(buffer));
                if (got > 0) {
                    if (streams[index].guest_port
                        && (size_t)got > MAX_GUEST_RESPONSE_BYTES - streams[index].response_bytes) {
                        send_error_frame(channel, WEB_MAGIC, streams[index].id, "response too large");
                        free_stream(&streams[index]);
                        continue;
                    }
                    streams[index].response_bytes += (size_t)got;
                    if (send_frame(channel, WEB_MAGIC, WEB_RESPONSE, 0, streams[index].id,
                                   buffer, (uint32_t)got) != 0) {
                        channel_ok = false;
                        break;
                    }
                } else if (got == 0 || (got < 0 && errno != EAGAIN && errno != EWOULDBLOCK && errno != EINTR)) {
                    if (send_frame(channel, WEB_MAGIC, WEB_CLOSE, 0, streams[index].id, NULL, 0) != 0) {
                        channel_ok = false;
                        break;
                    }
                    free_stream(&streams[index]);
                }
            }
        }
        if (workspace_index >= 0 && channel_ok
            && (fds[workspace_index].revents & (POLLIN | POLLHUP | POLLERR))) {
            for (;;) {
                uint8_t buffer[3800];
                ssize_t got = read(workspace.fd, buffer, sizeof(buffer));
                if (got > 0) {
                    if ((size_t)got > MAX_WORKSPACE_BYTES - workspace.bytes) {
                        send_error_frame(channel, WEB_MAGIC, workspace.id, "workspace archive too large");
                        workspace_reset(&workspace);
                        break;
                    }
                    workspace.bytes += (size_t)got;
                    if (send_frame(channel, WEB_MAGIC, WEB_RESPONSE, 0, workspace.id,
                                   buffer, (uint32_t)got) != 0) {
                        channel_ok = false;
                        break;
                    }
                    continue;
                }
                if (got < 0 && errno == EINTR) continue;
                if (got < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) break;
                uint16_t workspace_id = workspace.id;
                close(workspace.fd);
                workspace.fd = -1;
                int code = wait_child_quiet(workspace.pid);
                workspace.pid = -1;
                workspace_reset(&workspace);
                if (code == 0) {
                    if (send_frame(channel, WEB_MAGIC, WEB_CLOSE, 0, workspace_id, NULL, 0) != 0) {
                        channel_ok = false;
                    }
                } else {
                    send_error_frame(channel, WEB_MAGIC, workspace_id, "workspace export failed");
                }
                break;
            }
        }
    }
    workspace_reset(&workspace);
    for (size_t i = 0; i < MAX_WEB_STREAMS; i++) {
        if (streams[i].used) free_stream(&streams[i]);
    }
    if (log_fd >= 0) close(log_fd);
    close(channel);
    stop_server(server);
    return 0;
}

/* ------------------------------------------------------- Provider bridge */

typedef struct {
    bool used;
    uint16_t id;
    int local_fd;
    bool open_seen;
    bool meta_complete;
    bool end_seen;
    bool local_closed;
    uint32_t meta_len;
    size_t meta_received;
    size_t body_bytes;
    uint8_t rx[HEADER_BYTES + MAX_PAYLOAD];
    size_t rx_len;
    size_t rx_expected;
    bool header_parsed;
} bridge_stream;

static bridge_stream *bridge_find_id(bridge_stream streams[MAX_BRIDGE_STREAMS], uint16_t id) {
    for (size_t i = 0; i < MAX_BRIDGE_STREAMS; i++) {
        if (streams[i].used && streams[i].id == id) return &streams[i];
    }
    return NULL;
}

static void bridge_free(bridge_stream *stream) {
    if (stream->local_fd >= 0) close(stream->local_fd);
    memset(stream, 0, sizeof(*stream));
    stream->local_fd = -1;
    stream->rx_expected = HEADER_BYTES;
}

static void bridge_close_local(bridge_stream *stream) {
    if (stream->local_fd >= 0) {
        close(stream->local_fd);
        stream->local_fd = -1;
    }
    stream->local_closed = true;
}

static int bridge_send_cancel(int channel, const bridge_stream *stream) {
    return send_frame(channel, BRIDGE_MAGIC, BRIDGE_CANCEL, 0, stream->id, NULL, 0);
}

static bool bridge_forward_request_frame(int channel, bridge_stream *stream, uint8_t type,
                                         const uint8_t *payload, uint32_t length,
                                         bool *channel_ok) {
    if (type == BRIDGE_OPEN) {
        if (stream->open_seen || length < 4) return false;
        uint32_t total = get_be32(payload);
        if (total == 0 || total > MAX_BRIDGE_META_BYTES || length - 4 > total) return false;
        stream->meta_len = total;
        stream->meta_received = length - 4;
        stream->meta_complete = stream->meta_received == stream->meta_len;
        stream->open_seen = true;
    } else if (type == BRIDGE_META) {
        if (!stream->open_seen || stream->end_seen || stream->meta_complete
            || length > stream->meta_len - stream->meta_received) {
            return false;
        }
        stream->meta_received += length;
        stream->meta_complete = stream->meta_received == stream->meta_len;
    } else if (type == BRIDGE_BODY) {
        if (!stream->open_seen || !stream->meta_complete || stream->end_seen
            || length > MAX_BRIDGE_BODY_BYTES - stream->body_bytes) {
            return false;
        }
        stream->body_bytes += length;
    } else if (type == BRIDGE_END) {
        if (!stream->open_seen || !stream->meta_complete || stream->end_seen) return false;
        stream->end_seen = true;
    } else if (type != BRIDGE_CANCEL) {
        return false;
    }
    if (send_frame(channel, BRIDGE_MAGIC, type, 0, stream->id, payload, length) != 0) {
        *channel_ok = false;
        return false;
    }
    return true;
}

static int bridge_read_local(int channel, bridge_stream *stream, bool *channel_ok) {
    for (;;) {
        if (!stream->header_parsed) {
            if (stream->rx_len == HEADER_BYTES) {
                const uint8_t *header = stream->rx;
                if (memcmp(header, BRIDGE_MAGIC, 4) != 0 || header[5] != 0) return -1;
                uint32_t length = get_be32(header + 8);
                if (length > MAX_PAYLOAD) return -1;
                stream->rx_expected = HEADER_BYTES + length;
                stream->header_parsed = true;
            } else {
                size_t room = HEADER_BYTES - stream->rx_len;
                ssize_t count = recv(stream->local_fd, stream->rx + stream->rx_len, room, 0);
                if (count > 0) {
                    stream->rx_len += (size_t)count;
                    continue;
                }
                if (count == 0) return -1;
                if (errno == EINTR) continue;
                if (errno == EAGAIN || errno == EWOULDBLOCK) return 0;
                return -1;
            }
        }
        if (stream->rx_len < stream->rx_expected) {
            size_t room = stream->rx_expected - stream->rx_len;
            ssize_t count = recv(stream->local_fd, stream->rx + stream->rx_len, room, 0);
            if (count > 0) {
                stream->rx_len += (size_t)count;
                continue;
            }
            if (count == 0) return -1;
            if (errno == EINTR) continue;
            if (errno == EAGAIN || errno == EWOULDBLOCK) return 0;
            return -1;
        }
        uint8_t type = stream->rx[4];
        uint32_t length = (uint32_t)(stream->rx_expected - HEADER_BYTES);
        if (!bridge_forward_request_frame(channel, stream, type,
                                          stream->rx + HEADER_BYTES, length, channel_ok)) {
            return -1;
        }
        stream->rx_len = 0;
        stream->rx_expected = HEADER_BYTES;
        stream->header_parsed = false;
        if (!*channel_ok) return 0;
    }
}

static void bridge_handle_local_closed(int channel, bridge_stream *stream, bool *channel_ok) {
    bool tell_host = stream->open_seen && !stream->local_closed;
    bridge_close_local(stream);
    if (!stream->open_seen) {
        bridge_free(stream);
        return;
    }
    if (tell_host && bridge_send_cancel(channel, stream) != 0) {
        *channel_ok = false;
    }
}

static int setup_provider_socket(const char *path) {
    char directory[256];
    snprintf(directory, sizeof(directory), "%s", path);
    char *slash = strrchr(directory, '/');
    if (!slash) return -1;
    *slash = '\0';
    if (directory[0] != '\0' && mkdir(directory, 0755) != 0 && errno != EEXIST) return -1;
    unlink(path);
    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (fd < 0) return -1;
    struct sockaddr_un address;
    memset(&address, 0, sizeof(address));
    address.sun_family = AF_UNIX;
    if (strlen(path) >= sizeof(address.sun_path)) {
        close(fd);
        return -1;
    }
    snprintf(address.sun_path, sizeof(address.sun_path), "%s", path);
    if (bind(fd, (struct sockaddr *)&address, sizeof(address)) != 0
        || listen(fd, 16) != 0) {
        close(fd);
        unlink(path);
        return -1;
    }
    chmod(path, 0600);
    if (chown(path, NXA_UID, NXA_GID) != 0) {
        close(fd);
        unlink(path);
        return -1;
    }
    int flags = fcntl(fd, F_GETFL, 0);
    if (flags >= 0) fcntl(fd, F_SETFL, flags | O_NONBLOCK);
    return fd;
}

static int run_provider_agent(const char *channel_path, const char *socket_path) {
    signal(SIGPIPE, SIG_IGN);
    int channel = open_channel(channel_path);
    if (channel < 0) {
        fprintf(stderr, "nxa-webvm-agent: cannot open %s: %s\n", channel_path, strerror(errno));
        return 1;
    }
    int listener = setup_provider_socket(socket_path);
    if (listener < 0) {
        fprintf(stderr, "nxa-webvm-agent: cannot bind %s: %s\n", socket_path, strerror(errno));
        close(channel);
        return 1;
    }
    write_marker(PROVIDER_READY_PATH);
    bridge_stream streams[MAX_BRIDGE_STREAMS];
    for (size_t i = 0; i < MAX_BRIDGE_STREAMS; i++) {
        memset(&streams[i], 0, sizeof(streams[i]));
        streams[i].local_fd = -1;
        streams[i].rx_expected = HEADER_BYTES;
    }
    uint16_t next_id = 1;
    uint8_t payload[MAX_PAYLOAD];
    bool channel_ok = true;
    while (channel_ok) {
        struct pollfd fds[2 + MAX_BRIDGE_STREAMS];
        nfds_t count = 0;
        fds[count++] = (struct pollfd){.fd = channel, .events = POLLIN};
        fds[count++] = (struct pollfd){.fd = listener, .events = POLLIN};
        size_t local_index[MAX_BRIDGE_STREAMS];
        size_t local_count = 0;
        for (size_t i = 0; i < MAX_BRIDGE_STREAMS; i++) {
            if (streams[i].used && streams[i].local_fd >= 0) {
                local_index[local_count] = i;
                fds[count++] = (struct pollfd){.fd = streams[i].local_fd,
                                               .events = POLLIN | POLLHUP | POLLERR};
                local_count++;
            }
        }
        int ready = poll(fds, count, 100);
        if (ready < 0) {
            if (errno == EINTR) continue;
            break;
        }
        if (fds[0].revents & (POLLHUP | POLLERR | POLLNVAL)) break;
        if (fds[0].revents & POLLIN) {
            uint8_t type, status;
            uint16_t stream_id;
            uint32_t length = 0;
            if (receive_frame(channel, BRIDGE_MAGIC, &type, &status, &stream_id, payload, &length) != 0) {
                break;
            }
            bridge_stream *stream = bridge_find_id(streams, stream_id);
            if (!stream) continue;
            if (stream->local_fd >= 0) {
                if (send_frame(stream->local_fd, BRIDGE_MAGIC, type, status, 0, payload, length) != 0) {
                    bridge_close_local(stream);
                    if (bridge_send_cancel(channel, stream) != 0) {
                        channel_ok = false;
                        break;
                    }
                }
            }
            if (type == BRIDGE_CLOSE || type == BRIDGE_ERROR) {
                bridge_free(stream);
            }
        }
        if (fds[1].revents & POLLIN) {
            for (;;) {
                int client = accept(listener, NULL, NULL);
                if (client < 0) {
                    if (errno == EINTR) continue;
                    break;
                }
                int flags = fcntl(client, F_GETFL, 0);
                if (flags >= 0) fcntl(client, F_SETFL, flags | O_NONBLOCK);
                bridge_stream *slot = NULL;
                for (size_t i = 0; i < MAX_BRIDGE_STREAMS; i++) {
                    if (!streams[i].used) {
                        slot = &streams[i];
                        break;
                    }
                }
                if (!slot) {
                    close(client);
                    continue;
                }
                uint16_t id = 0;
                for (size_t tries = 0; tries < 65535; tries++) {
                    if (next_id == 0) next_id = 1;
                    uint16_t candidate = next_id++;
                    if (!bridge_find_id(streams, candidate)) {
                        id = candidate;
                        break;
                    }
                }
                if (id == 0) {
                    close(client);
                    continue;
                }
                memset(slot, 0, sizeof(*slot));
                slot->used = true;
                slot->id = id;
                slot->local_fd = client;
                slot->rx_expected = HEADER_BYTES;
            }
        }
        for (size_t i = 0; i < local_count && channel_ok; i++) {
            size_t index = local_index[i];
            bridge_stream *stream = &streams[index];
            if (!stream->used || stream->local_fd < 0) continue;
            struct pollfd *item = &fds[2 + i];
            if (item->revents & (POLLIN | POLLHUP | POLLERR)) {
                int result = bridge_read_local(channel, stream, &channel_ok);
                if (result < 0) {
                    bridge_handle_local_closed(channel, stream, &channel_ok);
                }
            }
        }
    }
    for (size_t i = 0; i < MAX_BRIDGE_STREAMS; i++) {
        if (streams[i].used) bridge_free(&streams[i]);
    }
    close(listener);
    unlink(socket_path);
    close(channel);
    return 0;
}

/* ---------------------------------------------------------------- main */

static void usage(const char *program) {
    fprintf(stderr,
            "usage: %s pty --channel PATH --mode tui|shell\n"
            "       %s web --channel PATH\n"
            "       %s provider [--channel PATH] [--socket PATH]\n",
            program, program, program);
}

int main(int argc, char **argv) {
    if (argc < 2) {
        usage(argv[0]);
        return 2;
    }
    if (strcmp(argv[1], "pty") == 0) {
        const char *channel = "/dev/hvc1";
        const char *mode = "tui";
        for (int i = 2; i < argc; i++) {
            if (strcmp(argv[i], "--channel") == 0 && i + 1 < argc) channel = argv[++i];
            else if (strcmp(argv[i], "--mode") == 0 && i + 1 < argc) mode = argv[++i];
            else {
                usage(argv[0]);
                return 2;
            }
        }
        if (strcmp(mode, "tui") != 0 && strcmp(mode, "shell") != 0) {
            usage(argv[0]);
            return 2;
        }
        return run_pty_agent(channel, mode);
    }
    if (strcmp(argv[1], "web") == 0) {
        const char *channel = "/dev/hvc3";
        for (int i = 2; i < argc; i++) {
            if (strcmp(argv[i], "--channel") == 0 && i + 1 < argc) channel = argv[++i];
            else {
                usage(argv[0]);
                return 2;
            }
        }
        return run_web_agent(channel);
    }
    if (strcmp(argv[1], "provider") == 0) {
        const char *channel = "/dev/hvc0";
        const char *socket_path = PROVIDER_SOCKET_PATH;
        for (int i = 2; i < argc; i++) {
            if (strcmp(argv[i], "--channel") == 0 && i + 1 < argc) channel = argv[++i];
            else if (strcmp(argv[i], "--socket") == 0 && i + 1 < argc) socket_path = argv[++i];
            else {
                usage(argv[0]);
                return 2;
            }
        }
        return run_provider_agent(channel, socket_path);
    }
    usage(argv[0]);
    return 2;
}
