//! Android `NativeActivity` shared library entrypoint for Resource Share Node Mesh (R.S.N.M).

/// Entrypoint invoked by Android's `android.app.NativeActivity` loader.
#[cfg(target_os = "android")]
// SAFETY: `android_main` is the exact unmangled symbol required by `android-activity`'s
// `native-activity` glue layer when loading `librsnm_android.so`.
#[expect(unsafe_code, reason = "Android NativeActivity requires unmangled android_main symbol")]
#[unsafe(no_mangle)]
pub extern "Rust" fn android_main(app: android_activity::AndroidApp) {
    if let Err(err) = rsnm_app::run_android(app) {
        eprintln!("rsnm-android fatal error: {err:#}");
    }
}
