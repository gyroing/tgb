#ifndef TGB_SERVO_H
#define TGB_SERVO_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef enum {
    TGB_OK = 0,
    TGB_INVALID_ARG = -1,
    TGB_INTERNAL_ERROR = -2
} TgbStatus;

const char* tgb_abi_version(void);
int         tgb_abi_validate_size(uint16_t cols, uint16_t rows);

#ifdef __cplusplus
}
#endif

#endif /* TGB_SERVO_H */
