/* Deterministic test-only OpenAI-compatible fixture for P2 runs.
 * Not installed in the production guest image. */
#define _DEFAULT_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <netinet/in.h>
#include <poll.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/socket.h>
#include <unistd.h>

static int send_all(int fd, const char *data, size_t length) {
    while (length > 0) {
        ssize_t n = send(fd, data, length, 0);
        if (n > 0) {
            data += n;
            length -= (size_t)n;
        } else if (n < 0 && errno == EINTR) {
            continue;
        } else {
            return -1;
        }
    }
    return 0;
}

static void send_sse_text(int fd, const char *text) {
    char chunk[2048];
    int n = snprintf(chunk, sizeof(chunk),
        "data: {\"choices\":[{\"delta\":{\"content\":\"%s\"},\"finish_reason\":null}]}\n\n", text);
    send_all(fd, chunk, (size_t)n);
    n = snprintf(chunk, sizeof(chunk),
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],"
        "\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":2}}\n\n");
    send_all(fd, chunk, (size_t)n);
    send_all(fd, "data: [DONE]\n\n", 14);
}

static void send_tool_call(int fd, const char *name, const char *arguments) {
    char chunk[4096];
    int n = snprintf(chunk, sizeof(chunk),
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call-9\","
        "\"function\":{\"name\":\"%s\",\"arguments\":\"%s\"}}]},\"finish_reason\":null}]}\n\n",
        name, arguments);
    send_all(fd, chunk, (size_t)n);
    n = snprintf(chunk, sizeof(chunk),
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}],"
        "\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":7}}\n\n");
    send_all(fd, chunk, (size_t)n);
    send_all(fd, "data: [DONE]\n\n", 14);
}

/* True when the latest occurrence of marker has no tool result after it. */
static int needs_tool(const char *body, const char *marker) {
    const char *pos = strstr(body, marker);
    if (!pos) return 0;
    const char *last = pos;
    while ((pos = strstr(pos + 1, marker)) != NULL) last = pos;
    return strstr(last, "\"role\":\"tool\"") == NULL;
}

static int read_request(int fd, char **body_out, char *path) {
    size_t capacity = 65536, used = 0;
    char *buffer = malloc(capacity);
    if (!buffer) return -1;
    size_t content_length = 0;
    int have_head = 0;
    for (;;) {
        if (used + 4096 >= capacity) {
            capacity *= 2;
            if (capacity > 2 * 1024 * 1024) { free(buffer); return -1; }
            char *grown = realloc(buffer, capacity);
            if (!grown) { free(buffer); return -1; }
            buffer = grown;
        }
        ssize_t n = recv(fd, buffer + used, 4096, 0);
        if (n <= 0) { free(buffer); return -1; }
        used += (size_t)n;
        buffer[used] = '\0';
        if (!have_head) {
            char *end = strstr(buffer, "\r\n\r\n");
            if (end) {
                have_head = 1;
                *end = '\0';
                sscanf(buffer, "%*s %255s", path);
                char *line = strstr(buffer, "\r\n");
                while (line) {
                    line += 2;
                    if (strncasecmp(line, "Content-Length:", 15) == 0) {
                        content_length = strtoul(line + 15, NULL, 10);
                        break;
                    }
                    line = strstr(line, "\r\n");
                }
                size_t head_len = (size_t)(end - buffer) + 4;
                memmove(buffer, buffer + head_len, used - head_len);
                used -= head_len;
            }
        }
        if (have_head && used >= content_length) {
            *body_out = buffer;
            return (int)used;
        }
    }
}

int main(int argc, char **argv) {
    int port = argc > 1 ? atoi(argv[1]) : 9999;
    signal(SIGPIPE, SIG_IGN);
    int listener = socket(AF_INET, SOCK_STREAM, 0);
    int yes = 1;
    setsockopt(listener, SOL_SOCKET, SO_REUSEADDR, &yes, sizeof(yes));
    struct sockaddr_in address = {
        .sin_family = AF_INET,
        .sin_port = htons((uint16_t)port),
        .sin_addr.s_addr = htonl(INADDR_LOOPBACK),
    };
    if (bind(listener, (struct sockaddr *)&address, sizeof(address)) != 0
        || listen(listener, 8) != 0) {
        perror("mock-model bind");
        return 1;
    }
    fprintf(stderr, "mock-model listening on %d\n", port);
    for (;;) {
        int client = accept(listener, NULL, NULL);
        if (client < 0) continue;
        char path[256] = "";
        char *body = NULL;
        int length = read_request(client, &body, path);
        if (length < 0) { close(client); continue; }
        if (strstr(path, "/models")) {
            const char *json = "{\"object\":\"list\",\"data\":[{\"id\":\"mock-model\",\"object\":\"model\"}]}";
            char response[512];
            int n = snprintf(response, sizeof(response),
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: %zu\r\nconnection: close\r\n\r\n%s",
                strlen(json), json);
            send_all(client, response, (size_t)n);
        } else {
            const char *head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
            send_all(client, head, strlen(head));
            if (body && strstr(body, "MOCK_SLOW")) {
                static const char first[] =
                    "data: {\"choices\":[{\"delta\":{\"content\":\"mock slow start\"},\"finish_reason\":null}]}\n\n";
                static const char piece[] =
                    "data: {\"choices\":[{\"delta\":{\"content\":\"x\"},\"finish_reason\":null}]}\n\n";
                static const char finish[] =
                    "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":2}}\n\n"
                    "data: [DONE]\n\n";
                int connected = send_all(client, first, strlen(first)) == 0;
                for (int i = 0; connected && i < 60; i++) {
                    usleep(150000);
                    connected = send_all(client, piece, strlen(piece)) == 0;
                }
                if (connected) send_all(client, finish, strlen(finish));
            } else if (body && needs_tool(body, "MOCK_TOOL")) {
                send_tool_call(client, "host_exec",
                    "{\\\"argv\\\":[\\\"/bin/sh\\\",\\\"-c\\\",\\\"echo host-exec-ok > /workspace/host-exec.txt\\\"]}");
            } else if (body && needs_tool(body, "MOCK_READ")) {
                send_tool_call(client, "host_read", "{\\\"path\\\":\\\"pty.txt\\\"}");
            } else if (body && strstr(body, "pty-works")) {
                send_sse_text(client, "nxa-read: pty-works");
            } else {
                send_sse_text(client, "mock says hi");
            }
        }
        close(client);
        free(body);
    }
}
