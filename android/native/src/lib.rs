//! `gitstat.core.Native` for the phone (and for the phone's tests on the PC or in the cloud):
//! the shared core's tree layout, status words, health, news and GitHub reader, JSON in and out (see `gitstat_core::phone`).

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::{jint, jstring};

/// Calls `f` on a Java string and hands back its answer, or throws a Java
/// `IllegalArgumentException` when the input is bad.
fn call(env: &mut JNIEnv, input: JString, f: fn(&str) -> Result<String, String>) -> jstring {
    call_with(env, input, f)
}

/// [`call`] for a closure.
fn call_with(
    env: &mut JNIEnv,
    input: JString,
    f: impl FnOnce(&str) -> Result<String, String>,
) -> jstring {
    let input: String = match env.get_string(&input) {
        Ok(s) => s.into(),
        Err(_) => return std::ptr::null_mut(),
    };
    match f(&input) {
        Ok(out) => env
            .new_string(out)
            .map_or(std::ptr::null_mut(), |s| s.into_raw()),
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

/// `Native.guard(input)`: what may run in a clone, from its config.
#[unsafe(no_mangle)]
pub extern "system" fn Java_gitstat_core_Native_guard<'a>(
    mut env: JNIEnv<'a>,
    _class: JClass<'a>,
    input: JString<'a>,
) -> jstring {
    call(&mut env, input, gitstat_core::phone::guard_json)
}

/// `Native.slug(url)`: `owner/name` of an address on GitHub, or an empty string.
#[unsafe(no_mangle)]
pub extern "system" fn Java_gitstat_core_Native_slug<'a>(
    mut env: JNIEnv<'a>,
    _class: JClass<'a>,
    url: JString<'a>,
) -> jstring {
    call(&mut env, url, gitstat_core::phone::slug)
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

/// `Native.detailsQuery(repos)`: the query reading a batch of repos.
#[unsafe(no_mangle)]
pub extern "system" fn Java_gitstat_core_Native_detailsQuery<'a>(
    mut env: JNIEnv<'a>,
    _class: JClass<'a>,
    input: JString<'a>,
) -> jstring {
    call(&mut env, input, gitstat_core::phone_github::details_query)
}

/// `Native.details(repos, response)`: the repos read from GitHub's answer.
#[unsafe(no_mangle)]
pub extern "system" fn Java_gitstat_core_Native_details<'a>(
    mut env: JNIEnv<'a>,
    _class: JClass<'a>,
    repos: JString<'a>,
    response: JString<'a>,
) -> jstring {
    let Ok(response) = env.get_string(&response).map(String::from) else {
        return std::ptr::null_mut();
    };
    call_with(&mut env, repos, |repos| {
        gitstat_core::phone_github::details_json(repos, &response)
    })
}

/// `Native.moreQuery(input)`: the query reading older history.
#[unsafe(no_mangle)]
pub extern "system" fn Java_gitstat_core_Native_moreQuery<'a>(
    mut env: JNIEnv<'a>,
    _class: JClass<'a>,
    input: JString<'a>,
) -> jstring {
    call(&mut env, input, gitstat_core::phone_github::more_query)
}

/// `Native.more(response, count)`: the older commits read from GitHub's answer.
#[unsafe(no_mangle)]
pub extern "system" fn Java_gitstat_core_Native_more<'a>(
    mut env: JNIEnv<'a>,
    _class: JClass<'a>,
    response: JString<'a>,
    count: jint,
) -> jstring {
    let count = usize::try_from(count).unwrap_or(0);
    call_with(&mut env, response, |r| {
        Ok(gitstat_core::phone_github::more_json(r, count))
    })
}

/// `Native.restQuery(input)`: the query reading more of a repo's branches.
#[unsafe(no_mangle)]
pub extern "system" fn Java_gitstat_core_Native_restQuery<'a>(
    mut env: JNIEnv<'a>,
    _class: JClass<'a>,
    input: JString<'a>,
) -> jstring {
    call(&mut env, input, gitstat_core::phone_github::rest_query)
}

/// `Native.rest(input, response)`: the branches read from GitHub's answer.
#[unsafe(no_mangle)]
pub extern "system" fn Java_gitstat_core_Native_rest<'a>(
    mut env: JNIEnv<'a>,
    _class: JClass<'a>,
    input: JString<'a>,
    response: JString<'a>,
) -> jstring {
    let Ok(response) = env.get_string(&response).map(String::from) else {
        return std::ptr::null_mut();
    };
    call_with(&mut env, input, |input| {
        gitstat_core::phone_github::rest_json(input, &response)
    })
}
