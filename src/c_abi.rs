//! Step 3: C-ABI boundary for `libtgb_servo.so` (enabled with `--features c-abi-so`).

use std::os::raw::{c_char, c_int};

#[repr(C)]
pub enum TgbStatus {
    Ok = 0,
    InvalidArg = -1,
    InternalError = -2,
}

#[no_mangle]
pub extern "C" fn tgb_abi_version() -> *const c_char {
    static VER: &[u8] = b"libtgb_servo-3.1.0\0";
    VER.as_ptr() as *const c_char
}

#[no_mangle]
pub extern "C" fn tgb_abi_validate_size(cols: u16, rows: u16) -> c_int {
    if cols < 4 || rows < 2 {
        TgbStatus::InvalidArg as c_int
    } else {
        TgbStatus::Ok as c_int
    }
}
