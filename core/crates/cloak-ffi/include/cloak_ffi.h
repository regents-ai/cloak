#ifndef CLOAK_FFI_H
#define CLOAK_FFI_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/// Free any UTF-8 C string returned by `cloak_ffi_*`. Safe to pass NULL.
void cloak_ffi_free_string(char *ptr);

/// Returns the cloak-ffi ABI version string (caller frees via `cloak_ffi_free_string`).
char *cloak_ffi_version(void);

/// Dispatch a stateless JSON request `{"op":"<domain.method>","params":{...}}`.
/// Returns JSON `{"ok":true,"result":...}` or `{"ok":false,"error":{"code":"...","message":"..."}}`.
/// Caller must free the returned string via `cloak_ffi_free_string`.
char *cloak_ffi_invoke(const char *request_json);

/// Sign one reviewed Boundless exact request. Borrow the 32-byte key for this call only.
/// Returns a transient PAYMENT-SIGNATURE header or NULL. Free via cloak_ffi_free_string.
char *cloak_ffi_boundless_sign(const char *json, const uint8_t *key, size_t key_len);

/// Open a stateful core engine handle (`redaction_map`, `rag`, `spend_ledger`, `permissions`,
/// `ai_profile`, `private_inbox`, `knowledge_history`, `bridge_journal`, `arc_journal`,
/// `mcp_firewall`, `memory_governor`).
/// Returns handle > 0 on success, or 0 on error (writing JSON error to `*out_error_json` if non-NULL).
uint64_t cloak_ffi_handle_open(const char *kind, const char *config_json, char **out_error_json);

/// Invoke an operation on an open handle. Returns JSON `{"ok":true,"result":...}` or error.
/// Caller must free the returned string via `cloak_ffi_free_string`.
char *cloak_ffi_handle_invoke(uint64_t handle, const char *op, const char *params_json);

/// Close and drop an open handle. Returns 1 if existed and closed, 0 otherwise.
int32_t cloak_ffi_handle_close(uint64_t handle);

#ifdef __cplusplus
}
#endif

#endif /* CLOAK_FFI_H */
