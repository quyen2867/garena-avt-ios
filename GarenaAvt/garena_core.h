// C FFI of the Rust core (rust/src/ffi.rs), ported from
// https://github.com/Yakayna/Garena-Avatar-Changer (MIT; see NOTICE).
#ifndef GARENA_CORE_H
#define GARENA_CORE_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

// Returns a JSON string, free with garena_free_string:
//   {"ok":true,"code":"done"}
//   {"ok":false,"code":"captcha_required","handle":N,"captcha_image":"<base64>"}
//   {"ok":false,"code":"<error>"}
char *garena_change_avatar(const char *account, const char *password,
                           const uint8_t *image, size_t image_len,
                           const char *model);
char *garena_continue_captcha(uint64_t handle, const char *answer);
void garena_cancel(uint64_t handle);

// 0 on success: *out/*out_len hold a Rust-owned buffer (garena_free_buffer).
// Non-zero on failure: *out_error holds a JSON string (garena_free_string).
int32_t garena_prepare_image(const uint8_t *image, size_t image_len,
                             uint8_t **out, size_t *out_len,
                             char **out_error);

char *garena_version(void);
void garena_free_string(char *ptr);
void garena_free_buffer(uint8_t *ptr, size_t len);

#ifdef __cplusplus
}
#endif

#endif
