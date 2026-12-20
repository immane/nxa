/*
 * nxa-webvm-install: receive a verified nxa binary on a private virtio
 * console and atomically install it as root. It deliberately does not parse
 * shell input, URLs or JSON. The guest image has no package manager or
 * network downloader in this path.
 */
#define _DEFAULT_SOURCE
#define _POSIX_C_SOURCE 200809L

#include "sha256.h"

#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <termios.h>
#include <time.h>
#include <unistd.h>

#define FRAME_MAGIC "NXI1"
#define HEADER_BYTES 12
#define PROTOCOL_VERSION 1
#define MAX_CHUNK_BYTES 4000
#define MAX_PAYLOAD_BYTES 65536
#define MAX_PACKAGE_BYTES (16 * 1024 * 1024)
#define MAX_BUILD_ID_BYTES 63

enum {
    FRAME_READY = 1,
    FRAME_BEGIN = 2,
    FRAME_DATA = 3,
    FRAME_COMMIT = 4,
    FRAME_ACK = 5,
    FRAME_ERROR = 6,
    FRAME_INSTALLED = 7,
};

enum {
    ERR_INVALID = 1,
    ERR_TOO_LARGE = 2,
    ERR_BUILD_ID = 3,
    ERR_DIGEST = 4,
    ERR_IO = 5,
    ERR_TIMEOUT = 6,
    ERR_PROTOCOL = 7,
};

typedef struct {
    int fd;
    uint64_t deadline_ms;
} channel;

static uint64_t monotonic_ms(void) {
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) return 0;
    return (uint64_t)now.tv_sec * 1000 + (uint64_t)now.tv_nsec / 1000000;
}

static int poll_fd(int fd, short events, uint64_t deadline_ms) {
    uint64_t now = monotonic_ms();
    int timeout = (now >= deadline_ms) ? 0 : (int)(deadline_ms - now);
    struct pollfd item = {.fd = fd, .events = events};
    for (;;) {
        int ready = poll(&item, 1, timeout);
        if (ready < 0 && errno == EINTR) {
            now = monotonic_ms();
            if (now >= deadline_ms) return 0;
            timeout = (int)(deadline_ms - now);
            continue;
        }
        if (ready <= 0) return ready;
        if (item.revents & (POLLERR | POLLHUP | POLLNVAL)) {
            if (item.revents & POLLIN) return 1;
            return -1;
        }
        return 1;
    }
}

static void store_be16(uint8_t *p, uint16_t value) {
    p[0] = (uint8_t)(value >> 8);
    p[1] = (uint8_t)value;
}

static void store_be32(uint8_t *p, uint32_t value) {
    p[0] = (uint8_t)(value >> 24);
    p[1] = (uint8_t)(value >> 16);
    p[2] = (uint8_t)(value >> 8);
    p[3] = (uint8_t)value;
}

static uint16_t load_be16(const uint8_t *p) {
    return (uint16_t)(((uint16_t)p[0] << 8) | p[1]);
}

static uint32_t load_be32(const uint8_t *p) {
    return ((uint32_t)p[0] << 24) | ((uint32_t)p[1] << 16) | ((uint32_t)p[2] << 8) | (uint32_t)p[3];
}

static int write_all(channel *ch, const void *data, size_t length) {
    const uint8_t *bytes = data;
    while (length > 0) {
        ssize_t written = write(ch->fd, bytes, length);
        if (written > 0) {
            bytes += written;
            length -= (size_t)written;
            continue;
        }
        if (written < 0 && errno == EINTR) continue;
        if (written < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
            if (poll_fd(ch->fd, POLLOUT, ch->deadline_ms) <= 0) return -1;
            continue;
        }
        return -1;
    }
    return 0;
}

static int send_frame(channel *ch, uint8_t type, uint8_t status, const void *payload, uint32_t length) {
    if (length > MAX_PAYLOAD_BYTES) return -1;
    uint8_t header[HEADER_BYTES];
    memcpy(header, FRAME_MAGIC, 4);
    header[4] = type;
    header[5] = status;
    header[6] = 0;
    header[7] = 0;
    store_be32(header + 8, length);
    if (write_all(ch, header, sizeof(header)) != 0) return -1;
    if (length > 0 && write_all(ch, payload, length) != 0) return -1;
    return 0;
}

static int send_error(channel *ch, uint8_t code, const char *message) {
    size_t length = strlen(message);
    if (length > 512) length = 512;
    return send_frame(ch, FRAME_ERROR, code, message, (uint32_t)length);
}

static int read_all(channel *ch, void *output, size_t length) {
    uint8_t *bytes = output;
    while (length > 0) {
        int ready = poll_fd(ch->fd, POLLIN, ch->deadline_ms);
        if (ready == 0) return 1; /* timeout */
        if (ready < 0) return -1;
        ssize_t count = read(ch->fd, bytes, length);
        if (count > 0) {
            bytes += count;
            length -= (size_t)count;
            continue;
        }
        if (count < 0 && (errno == EINTR || errno == EAGAIN || errno == EWOULDBLOCK)) continue;
        return -1;
    }
    return 0;
}

static int receive_frame(channel *ch, uint8_t *type, uint8_t *status, uint8_t *payload, uint32_t *length) {
    uint8_t header[HEADER_BYTES];
    int result = read_all(ch, header, sizeof(header));
    if (result != 0) return result;
    if (memcmp(header, FRAME_MAGIC, 4) != 0) return 2;
    *type = header[4];
    *status = header[5];
    *length = load_be32(header + 8);
    if (*length > MAX_PAYLOAD_BYTES) return 2;
    if (*length > 0) {
        result = read_all(ch, payload, *length);
        if (result != 0) return result;
    }
    return 0;
}

static bool valid_build_id(const char *value, size_t length) {
    if (length == 0 || length > MAX_BUILD_ID_BYTES) return false;
    for (size_t i = 0; i < length; i++) {
        unsigned char c = (unsigned char)value[i];
        if (!((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9')
              || c == '.' || c == '-' || c == '_')) {
            return false;
        }
    }
    return true;
}

static int read_build_id(const char *path, char *output, size_t capacity) {
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) return -1;
    ssize_t count = read(fd, output, capacity);
    int saved = errno;
    close(fd);
    errno = saved;
    if (count <= 0) return -1;
    while (count > 0 && (output[count - 1] == '\n' || output[count - 1] == '\r'
                         || output[count - 1] == ' ' || output[count - 1] == '\t')) {
        count--;
    }
    if (!valid_build_id(output, (size_t)count)) return -1;
    output[count] = '\0';
    return (int)count;
}

static int configure_channel(int fd) {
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

static int write_file(int fd, const uint8_t *data, size_t length) {
    while (length > 0) {
        ssize_t written = write(fd, data, length);
        if (written > 0) {
            data += written;
            length -= (size_t)written;
            continue;
        }
        if (written < 0 && errno == EINTR) continue;
        return -1;
    }
    return 0;
}

static int sync_directory(const char *path) {
    int fd = open(path, O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    if (fd < 0) return -1;
    int result = fsync(fd);
    close(fd);
    return result;
}

static int run_installer(const char *channel_path, const char *destination,
                         const char *build_id_path, int timeout_seconds) {
    int channel_fd = open(channel_path, O_RDWR | O_NOCTTY | O_CLOEXEC);
    if (channel_fd < 0) {
        fprintf(stderr, "nxa-webvm-install: cannot open %s: %s\n", channel_path, strerror(errno));
        return 1;
    }
    if (configure_channel(channel_fd) != 0) {
        fprintf(stderr, "nxa-webvm-install: cannot configure %s: %s\n", channel_path, strerror(errno));
        close(channel_fd);
        return 1;
    }
    uint64_t started = monotonic_ms();
    channel ch = {.fd = channel_fd, .deadline_ms = started + (uint64_t)timeout_seconds * 1000};
    char expected_build_id[MAX_BUILD_ID_BYTES + 1];
    int build_id_length = read_build_id(build_id_path, expected_build_id, sizeof(expected_build_id));
    if (build_id_length <= 0) {
        send_error(&ch, ERR_IO, "guest build id is missing or invalid");
        fprintf(stderr, "nxa-webvm-install: invalid guest build id\n");
        close(channel_fd);
        return 1;
    }

    uint8_t ready[128];
    size_t ready_length = 10 + (size_t)build_id_length;
    store_be16(ready, PROTOCOL_VERSION);
    store_be16(ready + 2, MAX_CHUNK_BYTES);
    store_be32(ready + 4, MAX_PACKAGE_BYTES);
    store_be16(ready + 8, (uint16_t)build_id_length);
    memcpy(ready + 10, expected_build_id, (size_t)build_id_length);
    if (send_frame(&ch, FRAME_READY, 0, ready, (uint32_t)ready_length) != 0) {
        fprintf(stderr, "nxa-webvm-install: cannot send ready\n");
        close(channel_fd);
        return 1;
    }

    uint8_t *payload = malloc(MAX_PAYLOAD_BYTES);
    if (!payload) {
        close(channel_fd);
        return 1;
    }
    uint8_t type, status;
    uint32_t length;
    int rc = receive_frame(&ch, &type, &status, payload, &length);
    if (rc != 0) {
        send_error(&ch, rc == 1 ? ERR_TIMEOUT : ERR_PROTOCOL, rc == 1 ? "timed out waiting for package" : "invalid begin frame");
        fprintf(stderr, "nxa-webvm-install: no valid package begin (%d)\n", rc);
        free(payload);
        close(channel_fd);
        return 1;
    }
    if (type != FRAME_BEGIN || length < 42) {
        send_error(&ch, ERR_PROTOCOL, "expected begin frame");
        free(payload);
        close(channel_fd);
        return 1;
    }
    uint16_t version = load_be16(payload);
    uint32_t package_bytes = load_be32(payload + 4);
    uint8_t expected_digest[32];
    memcpy(expected_digest, payload + 8, sizeof(expected_digest));
    uint16_t id_length = load_be16(payload + 40);
    if (version != PROTOCOL_VERSION || (size_t)length != 42 + (size_t)id_length || id_length == 0
        || id_length > MAX_BUILD_ID_BYTES) {
        send_error(&ch, ERR_PROTOCOL, "invalid begin fields");
        free(payload);
        close(channel_fd);
        return 1;
    }
    if (package_bytes == 0 || package_bytes > MAX_PACKAGE_BYTES) {
        send_error(&ch, ERR_TOO_LARGE, "package exceeds the size limit");
        free(payload);
        close(channel_fd);
        return 1;
    }
    if (id_length != (uint16_t)build_id_length
        || memcmp(payload + 42, expected_build_id, (size_t)id_length) != 0) {
        send_error(&ch, ERR_BUILD_ID, "package build id does not match this image");
        free(payload);
        close(channel_fd);
        return 1;
    }

    size_t destination_length = strlen(destination);
    if (destination_length == 0 || destination[destination_length - 1] == '/'
        || destination_length > 4000) {
        send_error(&ch, ERR_IO, "invalid destination");
        free(payload);
        close(channel_fd);
        return 1;
    }
    char temp_path[4096];
    snprintf(temp_path, sizeof(temp_path), "%s.nxa-install-XXXXXX", destination);
    int temp_fd = mkstemp(temp_path);
    if (temp_fd < 0 || fchmod(temp_fd, 0600) != 0) {
        if (temp_fd >= 0) close(temp_fd);
        send_error(&ch, ERR_IO, "cannot create staging file");
        free(payload);
        close(channel_fd);
        return 1;
    }

    nxa_sha256_ctx hash;
    nxa_sha256_init(&hash);
    uint32_t received = 0;
    bool failed = false;
    uint8_t response[36];
    store_be32(response, 0);
    if (send_frame(&ch, FRAME_ACK, 0, response, 4) != 0) {
        close(temp_fd);
        unlink(temp_path);
        free(payload);
        close(channel_fd);
        return 1;
    }
    for (;;) {
        rc = receive_frame(&ch, &type, &status, payload, &length);
        if (rc != 0) {
            send_error(&ch, rc == 1 ? ERR_TIMEOUT : ERR_PROTOCOL, rc == 1 ? "timed out" : "invalid frame");
            failed = true;
            break;
        }
        if (type == FRAME_DATA) {
            if (length == 0 || length > MAX_CHUNK_BYTES || package_bytes - received < length) {
                send_error(&ch, ERR_PROTOCOL, "invalid data frame");
                failed = true;
                break;
            }
            if (write_file(temp_fd, payload, length) != 0) {
                send_error(&ch, ERR_IO, "cannot write staging file");
                failed = true;
                break;
            }
            nxa_sha256_update(&hash, payload, length);
            received += length;
            store_be32(response, received);
            if (send_frame(&ch, FRAME_ACK, 0, response, 4) != 0) {
                failed = true;
                break;
            }
        } else if (type == FRAME_COMMIT) {
            if (length != 0) {
                send_error(&ch, ERR_PROTOCOL, "commit must be empty");
                failed = true;
                break;
            }
            if (received != package_bytes) {
                send_error(&ch, ERR_DIGEST, "package size does not match");
                failed = true;
                break;
            }
            uint8_t actual_digest[32];
            nxa_sha256_final(&hash, actual_digest);
            if (memcmp(actual_digest, expected_digest, 32) != 0) {
                send_error(&ch, ERR_DIGEST, "package digest does not match");
                failed = true;
                break;
            }
            if (fsync(temp_fd) != 0 || fchmod(temp_fd, 0755) != 0) {
                send_error(&ch, ERR_IO, "cannot finalize staging file");
                failed = true;
                break;
            }
            if (close(temp_fd) != 0) {
                temp_fd = -1;
                send_error(&ch, ERR_IO, "cannot close staging file");
                failed = true;
                break;
            }
            temp_fd = -1;
            if (rename(temp_path, destination) != 0) {
                send_error(&ch, ERR_IO, "cannot atomically replace destination");
                failed = true;
                break;
            }
            char directory[4096];
            snprintf(directory, sizeof(directory), "%s", destination);
            char *slash = strrchr(directory, '/');
            if (slash) {
                *slash = '\0';
                if (directory[0] == '\0') strcpy(directory, "/");
                sync_directory(directory);
            }
            store_be32(response, received);
            memcpy(response + 4, actual_digest, 32);
            send_frame(&ch, FRAME_INSTALLED, 0, response, sizeof(response));
            fprintf(stderr, "nxa-webvm-install: installed %u bytes\n", received);
            free(payload);
            close(channel_fd);
            return 0;
        } else {
            send_error(&ch, ERR_PROTOCOL, "expected data or commit");
            failed = true;
            break;
        }
    }

    if (failed) {
        if (temp_fd >= 0) close(temp_fd);
        unlink(temp_path);
        fprintf(stderr, "nxa-webvm-install: installation rejected\n");
    }
    free(payload);
    close(channel_fd);
    return 1;
}

static void usage(const char *program) {
    fprintf(stderr,
            "usage: %s --channel PATH --dest PATH --build-id-file PATH [--timeout SECONDS]\n",
            program);
}

int main(int argc, char **argv) {
    const char *channel_path = "/dev/hvc0";
    const char *destination = "/usr/bin/nxa";
    const char *build_id_path = "/etc/nxa-webvm/build-id";
    int timeout_seconds = 45;
    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "--channel") == 0 && i + 1 < argc) {
            channel_path = argv[++i];
        } else if (strcmp(argv[i], "--dest") == 0 && i + 1 < argc) {
            destination = argv[++i];
        } else if (strcmp(argv[i], "--build-id-file") == 0 && i + 1 < argc) {
            build_id_path = argv[++i];
        } else if (strcmp(argv[i], "--timeout") == 0 && i + 1 < argc) {
            char *end = NULL;
            long value = strtol(argv[++i], &end, 10);
            if (!end || *end != '\0' || value < 1 || value > 3600) {
                usage(argv[0]);
                return 2;
            }
            timeout_seconds = (int)value;
        } else {
            usage(argv[0]);
            return 2;
        }
    }
    return run_installer(channel_path, destination, build_id_path, timeout_seconds);
}
