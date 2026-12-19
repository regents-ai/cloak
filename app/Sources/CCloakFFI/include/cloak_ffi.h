#ifndef CLOAK_FFI_H
#define CLOAK_FFI_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

void cloak_ffi_free_string(char *ptr);
char *cloak_ffi_version(void);
char *cloak_ffi_invoke(const char *request_json);
char *cloak_ffi_boundless_sign(const char *json, const uint8_t *key, size_t key_len);
uint64_t cloak_ffi_handle_open(const char *kind, const char *config_json, char **out_error_json);
char *cloak_ffi_handle_invoke(uint64_t handle, const char *op, const char *params_json);
int32_t cloak_ffi_handle_close(uint64_t handle);

#ifdef __cplusplus
}
#endif

#endif /* CLOAK_FFI_H */
