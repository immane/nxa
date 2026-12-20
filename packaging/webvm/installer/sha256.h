#ifndef NXA_SHA256_H
#define NXA_SHA256_H

#include <stddef.h>
#include <stdint.h>

typedef struct {
    uint32_t state[8];
    uint64_t bits;
    uint8_t buffer[64];
    size_t buffered;
} nxa_sha256_ctx;

void nxa_sha256_init(nxa_sha256_ctx *ctx);
void nxa_sha256_update(nxa_sha256_ctx *ctx, const void *data, size_t length);
void nxa_sha256_final(nxa_sha256_ctx *ctx, uint8_t digest[32]);

#endif
