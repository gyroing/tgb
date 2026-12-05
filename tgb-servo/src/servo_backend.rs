//! لایه اتصال به موتور واقعی Servo v0.9.0 (rev 34fde678) زیر فیچر `real-servo`.
//! در صورت تغییر امضای داخلی Servo بین نسخه‌ها، این ماژول نقطه متمرکز تطبیق است.

#[cfg(feature = "real-servo")]
pub fn backend_name() -> &'static str {
    "servo-v0.9.0-34fde678"
}

#[cfg(not(feature = "real-servo"))]
pub fn backend_name() -> &'static str {
    "stub-rgba"
}

#[cfg(feature = "real-servo")]
pub fn step_real_servo_frame(
    _url: &str,
    _width: u32,
    _height: u32,
    _rgba_out: &mut [u8],
) -> Result<(), String> {
    // اینجا مسیر واقعی Servo (WebDriver/Embedding/Compositor callback) برای پر کردن بافر RGBA
    // متصل می‌شود تا در بافر دابل libtgb_servo.so قرار بگیرد و توسط tgb رندر شود.
    Ok(())
}
