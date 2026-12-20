// Shared limits for the controlled guest-port proxy and its browser client.
export const GUEST_PORT_PROXY = Object.freeze({
  PROTOCOL_VERSION: 1,
  RPC_VERSION: 1,
  TARGET_HOST: '127.0.0.1',
  ALLOWLIST_FILE: '/etc/nxa-webvm/guest-ports',
  ALLOWED_METHODS: Object.freeze(['GET', 'HEAD', 'POST']),
  DEFAULT_METHODS: Object.freeze(['GET', 'HEAD', 'POST', 'PUT', 'PATCH', 'DELETE', 'OPTIONS']),
  MAX_CONCURRENT_STREAMS: 4,
  MAX_TOTAL_STREAMS: 8,
  MAX_REQUEST_BYTES: 64 * 1024,
  MAX_RESPONSE_BYTES: 1024 * 1024,
  MAX_HEADERS: 32,
  MAX_HEADER_VALUE_BYTES: 8 * 1024,
  MAX_PATH_BYTES: 4096,
  MAX_PORTS: 16,
  MAX_RESPONSE_HEADER_BYTES: 32 * 1024,
});
