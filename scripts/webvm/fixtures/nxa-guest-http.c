/*
 * Test-only guest HTTP/SSE fixture for the P3 guest-port proxy. Not installed
 * in the production rootfs. Listens on 127.0.0.1:<port> and forks per client.
 */
#define _DEFAULT_SOURCE
#define _GNU_SOURCE

#include <arpa/inet.h>
#include <errno.h>
#include <netinet/in.h>
#include <signal.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/socket.h>
#include <unistd.h>

#define MAX_REQUEST_BYTES (128 * 1024)

typedef struct {
    char method[16];
    char path[256];
    char authorization[256];
    char host[128];
    size_t content_length;
    const uint8_t *body;
    size_t body_length;
} http_request;

static int send_all(int fd, const void *data, size_t length) {
    const uint8_t *bytes = data;
    while (length > 0) {
        ssize_t sent = send(fd, bytes, length, 0);
        if (sent > 0) {
            bytes += sent;
            length -= (size_t)sent;
            continue;
        }
        if (sent < 0 && errno == EINTR) continue;
        return -1;
    }
    return 0;
}

static void copy_bounded(char *output, size_t capacity, const uint8_t *data, size_t length) {
    while (length > 0 && (data[0] == ' ' || data[0] == '\t')) {
        data++;
        length--;
    }
    while (length > 0 && (data[length - 1] == ' ' || data[length - 1] == '\t')) length--;
    if (length >= capacity) length = capacity - 1;
    memcpy(output, data, length);
    output[length] = '\0';
}

static bool parse_request(int fd, http_request *request, uint8_t **buffer_out) {
    memset(request, 0, sizeof(*request));
    uint8_t *buffer = malloc(MAX_REQUEST_BYTES);
    if (!buffer) return false;
    size_t used = 0;
    size_t header_end = 0;
    bool found = false;
    while (used < MAX_REQUEST_BYTES) {
        ssize_t count = recv(fd, buffer + used, MAX_REQUEST_BYTES - used, 0);
        if (count <= 0) {
            free(buffer);
            return false;
        }
        size_t scan = used >= (size_t)count + 3 ? used - (size_t)count - 3 : 0;
        used += (size_t)count;
        for (size_t i = scan; i + 3 < used; i++) {
            if (buffer[i] == '\r' && buffer[i + 1] == '\n'
                && buffer[i + 2] == '\r' && buffer[i + 3] == '\n') {
                header_end = i;
                found = true;
                break;
            }
        }
        if (found) break;
    }
    if (!found) {
        free(buffer);
        return false;
    }

    size_t line_end = 0;
    while (line_end < header_end && !(line_end + 1 < header_end && buffer[line_end] == '\r' && buffer[line_end + 1] == '\n')) {
        line_end++;
    }
    size_t method_end = 0;
    while (method_end < line_end && buffer[method_end] != ' ') method_end++;
    size_t target_start = method_end + 1;
    size_t target_end = target_start;
    while (target_end < line_end && buffer[target_end] != ' ') target_end++;
    if (method_end == 0 || method_end >= sizeof(request->method)
        || target_start >= target_end || target_end >= target_start + sizeof(request->path)) {
        free(buffer);
        return false;
    }
    memcpy(request->method, buffer, method_end);
    request->method[method_end] = '\0';
    size_t target_length = target_end - target_start;
    memcpy(request->path, buffer + target_start, target_length);
    request->path[target_length] = '\0';

    size_t position = line_end + 2;
    while (position < header_end) {
        size_t end = position;
        while (end < header_end && !(end + 1 < header_end && buffer[end] == '\r' && buffer[end + 1] == '\n')) end++;
        const uint8_t *line = buffer + position;
        size_t line_length = end - position;
        const uint8_t *colon = memchr(line, ':', line_length);
        if (colon && colon > line) {
            size_t name_length = (size_t)(colon - line);
            const uint8_t *value = colon + 1;
            size_t value_length = line + line_length - value;
            if (name_length == 13 && strncasecmp((const char *)line, "authorization", 13) == 0) {
                copy_bounded(request->authorization, sizeof(request->authorization), value, value_length);
            } else if (name_length == 4 && strncasecmp((const char *)line, "host", 4) == 0) {
                copy_bounded(request->host, sizeof(request->host), value, value_length);
            } else if (name_length == 14 && strncasecmp((const char *)line, "content-length", 14) == 0) {
                char number[32];
                copy_bounded(number, sizeof(number), value, value_length);
                request->content_length = (size_t)strtoul(number, NULL, 10);
            }
        }
        position = end + 2;
    }
    size_t body_offset = header_end + 4;
    if (request->content_length > MAX_REQUEST_BYTES - body_offset) {
        free(buffer);
        return false;
    }
    while (used < body_offset + request->content_length) {
        ssize_t count = recv(fd, buffer + used, MAX_REQUEST_BYTES - used, 0);
        if (count <= 0) {
            free(buffer);
            return false;
        }
        used += (size_t)count;
    }
    request->body = buffer + body_offset;
    request->body_length = request->content_length;
    *buffer_out = buffer;
    return true;
}

static bool path_is(const char *path, const char *expected) {
    size_t length = strlen(expected);
    return strncmp(path, expected, length) == 0 && (path[length] == '\0' || path[length] == '?');
}

static void respond(int fd, bool head_only, int status, const char *reason,
                    const char *content_type, const char *extra_headers,
                    const void *body, size_t body_length) {
    char head[1024];
    int length = snprintf(head, sizeof(head),
        "HTTP/1.1 %d %s\r\nContent-Type: %s\r\nContent-Length: %zu\r\n"
        "Connection: close\r\n%s\r\n",
        status, reason, content_type, body_length, extra_headers ? extra_headers : "");
    if (length <= 0 || (size_t)length >= sizeof(head)) return;
    if (send_all(fd, head, (size_t)length) != 0) return;
    if (!head_only && body_length > 0) send_all(fd, body, body_length);
}

static void handle_stream(int fd, bool head_only) {
    static const char head[] =
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n"
        "Cache-Control: no-cache\r\nConnection: close\r\n\r\n";
    if (send_all(fd, head, sizeof(head) - 1) != 0 || head_only) return;
    static const char *events[] = {
        "data: {\"seq\":1}\n\n",
        "data: {\"seq\":2}\n\n",
        "data: [DONE]\n\n",
    };
    for (size_t i = 0; i < sizeof(events) / sizeof(events[0]); i++) {
        if (send_all(fd, events[i], strlen(events[i])) != 0) return;
        usleep(50000);
    }
}

static void handle_hold(int fd, bool head_only) {
    static const char head[] =
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n"
        "Cache-Control: no-cache\r\nConnection: close\r\n\r\n";
    if (send_all(fd, head, sizeof(head) - 1) != 0 || head_only) return;
    for (int i = 0; i < 300; i++) {
        if (send_all(fd, ": hold\n\n", 8) != 0) return;
        usleep(100000);
    }
}

static void handle_big(int fd, bool head_only) {
    static const char head[] =
        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\n"
        "Connection: close\r\n\r\n";
    if (send_all(fd, head, sizeof(head) - 1) != 0 || head_only) return;
    uint8_t chunk[3800];
    memset(chunk, 'B', sizeof(chunk));
    for (int i = 0; i < 600; i++) {
        if (send_all(fd, chunk, sizeof(chunk)) != 0) return;
    }
}

static void handle_request(int fd) {
    http_request request;
    uint8_t *buffer = NULL;
    if (!parse_request(fd, &request, &buffer)) {
        respond(fd, false, 400, "Bad Request", "text/plain", NULL, "bad request\n", 12);
        return;
    }
    bool head_only = strcmp(request.method, "HEAD") == 0;
    if (path_is(request.path, "/hello")) {
        static const char html[] =
            "<!doctype html><html><head><meta charset=\"utf-8\">"
            "<title>Guest Port App</title></head><body>"
            "<div id=\"guest-ok\">guest-hello</div>"
            "<script>"
            "try{parent.document.body.setAttribute('data-guest-pwned','1');}catch(error){}"
            "document.documentElement.setAttribute('data-script','ran');"
            "document.documentElement.setAttribute('data-origin',String(window.origin));"
            "</script></body></html>";
        respond(fd, head_only, 200, "OK", "text/html; charset=utf-8", NULL, html, strlen(html));
    } else if (path_is(request.path, "/forbid")) {
        static const char html[] =
            "<!doctype html><html><head><meta charset=\"utf-8\"><title>Forbidden Frame</title></head>"
            "<body><p id=\"forbid-body\">frame-denied</p></body></html>";
        respond(fd, head_only, 200, "OK", "text/html; charset=utf-8",
            "X-Frame-Options: DENY\r\n"
            "Content-Security-Policy: default-src 'none'; frame-ancestors 'none'\r\n",
            html, strlen(html));
    } else if (path_is(request.path, "/auth")) {
        char body[1024];
        size_t shown = request.body_length < 512 ? request.body_length : 512;
        int length = snprintf(body, sizeof(body),
            "method=%s\nhost=%s\nauthorization=%s\nbody=%.*s\n",
            request.method, request.host, request.authorization, (int)shown,
            request.body ? (const char *)request.body : "");
        if (length < 0) length = 0;
        if ((size_t)length >= sizeof(body)) length = (int)sizeof(body) - 1;
        respond(fd, head_only, 200, "OK", "text/plain; charset=utf-8", NULL, body, (size_t)length);
    } else if (path_is(request.path, "/sse")) {
        handle_stream(fd, head_only);
    } else if (path_is(request.path, "/hold")) {
        handle_hold(fd, head_only);
    } else if (path_is(request.path, "/big")) {
        handle_big(fd, head_only);
    } else if (path_is(request.path, "/health")) {
        respond(fd, head_only, 200, "OK", "text/plain", NULL, "ok\n", 3);
    } else {
        respond(fd, head_only, 404, "Not Found", "text/plain", NULL, "not found\n", 10);
    }
    free(buffer);
}

int main(int argc, char **argv) {
    int port = argc > 1 ? atoi(argv[1]) : 18080;
    if (port <= 0 || port > 65535) {
        fprintf(stderr, "invalid port\n");
        return 2;
    }
    signal(SIGPIPE, SIG_IGN);
    signal(SIGCHLD, SIG_IGN);
    int listener = socket(AF_INET, SOCK_STREAM, 0);
    if (listener < 0) {
        perror("socket");
        return 1;
    }
    int yes = 1;
    setsockopt(listener, SOL_SOCKET, SO_REUSEADDR, &yes, sizeof(yes));
    struct sockaddr_in address = {
        .sin_family = AF_INET,
        .sin_port = htons((uint16_t)port),
        .sin_addr.s_addr = htonl(INADDR_LOOPBACK),
    };
    if (bind(listener, (struct sockaddr *)&address, sizeof(address)) != 0
        || listen(listener, 32) != 0) {
        perror("bind/listen");
        close(listener);
        return 1;
    }
    fprintf(stderr, "nxa-guest-http listening on 127.0.0.1:%d\n", port);
    for (;;) {
        int client = accept(listener, NULL, NULL);
        if (client < 0) {
            if (errno == EINTR) continue;
            break;
        }
        pid_t child = fork();
        if (child < 0) {
            close(client);
            continue;
        }
        if (child == 0) {
            close(listener);
            handle_request(client);
            close(client);
            _exit(0);
        }
        close(client);
    }
    close(listener);
    return 0;
}
