//! `gitstat.core.Native` for the phone (and for the phone's tests on the PC or in the cloud):
//! the shared core's tree layout, status words, health and news, JSON in and out (see `gitstat_core::phone`).

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::jstring;

/// Calls `f` on a Java string and hands back its answer, or throws a Java
/// `IllegalArgumentException` when the input is bad.
fn call(env: &mut JNIEnv, input: JString, f: fn(&str) -> Result<String, String>) -> jstring {
    let input: String = match env.get_string(&input) {
        Ok(s) => s.into(),
        Err(_) => return std::ptr::null_mut(),
    };
    match f(&input) {
        Ok(out) => env.new_string(out).map_or(std::ptr::null_mut(), |s| s.into_raw()),
        Err(e) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", e);
            std::ptr::null_mut()
        }
    }
}

/// `Native.layout(input)`: a tree's layout.
#[unsafe(no_mangle)]
pub extern "system" fn Java_gitstat_core_Native_layout<'a>(
    mut env: JNIEnv<'a>,
    _class: JClass<'a>,
    input: JString<'a>,
) -> jstring {
    call(&mut env, input, gitstat_core::phone::layout_json)
}

/// `Native.status(input)`: a clone's state in words.
#[unsafe(no_mangle)]
pub extern "system" fn Java_gitstat_core_Native_status<'a>(
    mut env: JNIEnv<'a>,
    _class: JClass<'a>,
    input: JString<'a>,
) -> jstring {
    call(&mut env, input, gitstat_core::phone::status_json)
}

/// `Native.health(input)`: a repo's health.
#[unsafe(no_mangle)]
pub extern "system" fn Java_gitstat_core_Native_health<'a>(
    mut env: JNIEnv<'a>,
    _class: JClass<'a>,
    input: JString<'a>,
) -> jstring {
    call(&mut env, input, gitstat_core::phone::health_json)
}

/// `Native.news(input)`: the pull requests with news since the last read.
#[unsafe(no_mangle)]
pub extern "system" fn Java_gitstat_core_Native_news<'a>(
    mut env: JNIEnv<'a>,
    _class: JClass<'a>,
    input: JString<'a>,
) -> jstring {
    call(&mut env, input, gitstat_core::phone::news_json)
}
