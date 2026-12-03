//! `gitstat.core.Native` for the phone (and for the phone's tests on the PC or in the cloud):
//! the shared core's tree layout, JSON in and out (see `gitstat_core::phone`).

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::jstring;

/// `Native.layout(input)`: the layout's JSON, or a Java `IllegalArgumentException` when the
/// input is bad.
#[unsafe(no_mangle)]
pub extern "system" fn Java_gitstat_core_Native_layout<'a>(
    mut env: JNIEnv<'a>,
    _class: JClass<'a>,
    input: JString<'a>,
) -> jstring {
    let input: String = match env.get_string(&input) {
        Ok(s) => s.into(),
        Err(_) => return std::ptr::null_mut(),
    };
    match gitstat_core::phone::layout_json(&input) {
        Ok(out) => env.new_string(out).map_or(std::ptr::null_mut(), |s| s.into_raw()),
        Err(e) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", e);
            std::ptr::null_mut()
        }
    }
}
