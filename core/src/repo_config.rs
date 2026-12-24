//! Repo config that would make gitstat's own git calls run a program, or send them elsewhere.
//!
//! gitstat reads and fetches every repo it finds by itself. A fresh clone never copies
//! `.git/config`, but a repo folder copied in from a zip, another PC or a download keeps it,
//! and some keys there make git run a command (`core.fsmonitor` on `status`, credential
//! helpers on `fetch`, a filter's `clean` command on `status`) or fetch through someone else's
//! server (`http.proxy`). So only settings known to be harmless pass: [`classify`] says what
//! gitstat may do in a repo from its own config's entries. The PC and the phone share it.

use crate::status::WARNING;

/// What gitstat may run in a repo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Guard {
    /// Every setting in the repo's config is known to be harmless: behave as always.
    Safe,
    /// The key (as git lists it, lowercased) could run a program or change where a fetch goes:
    /// never fetch, and keep every other call off the network and `core.fsmonitor`.
    Risky(String),
    /// The key runs a program on status itself (a filter), which no override turns off: run no
    /// git at all.
    Blocked(String),
    /// git didn't answer when asked for the config, for this reason: run nothing until it does.
    Unread(String),
}

impl Guard {
    /// What the repo shows instead of an error, if anything.
    pub fn warning(&self) -> Option<String> {
        match self {
            Guard::Safe => None,
            Guard::Risky(key) => Some(format!("{WARNING} ({key}): not fetched")),
            Guard::Blocked(key) => Some(format!("{WARNING} ({key}): not checked")),
            Guard::Unread(why) => Some(why.clone()),
        }
    }
}

/// A config entry: its key, lowercased, and its value (`None` for a key with none).
pub type Entry = (String, Option<String>);

/// The worst of `entries`: any blocking key wins over a risky one. `git_reads` says whether git
/// itself reads a section this file doesn't list; other tools keep settings of their own in
/// `.git/config`, which nothing here ever looks at.
pub fn classify(entries: &[Entry], git_reads: &dyn Fn(&str) -> bool) -> Guard {
    let mut risky = None;
    for (key, value) in entries {
        match level(key, value.as_deref().unwrap_or("true").trim(), git_reads) {
            Level::Blocked => return Guard::Blocked(key.clone()),
            Level::Risky if risky.is_none() => risky = Some(key.clone()),
            Level::Risky | Level::Safe => {}
        }
    }
    risky.map_or(Guard::Safe, Guard::Risky)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    Safe,
    Risky,
    Blocked,
}

/// Sections none of whose settings can run a program or reach a server in the few read-only
/// commands gitstat runs (`status`, `log`, `show`, `for-each-ref`, `rev-list` and a `fetch`
/// without submodules, hooks or maintenance). What each can do elsewhere doesn't matter here:
/// `alias` never replaces a built-in command, `diff` commands don't run for line counts, and
/// `url` rewrites an address the same file could name in the first place.
const SAFE_SECTIONS: &[&str] = &[
    "add",
    "advice",
    "alias",
    "am",
    "apply",
    "author",
    "blame",
    "branch",
    "browser",
    "checkout",
    "clean",
    "clone",
    "color",
    "column",
    "commit",
    "commitgraph",
    "committer",
    "completion",
    "diff",
    "difftool",
    "extensions",
    "feature",
    "format",
    "fsck",
    "gc",
    "gitcvs",
    "gitweb",
    "gpg",
    "grep",
    "gui",
    "guitool",
    "help",
    "i18n",
    "imap",
    "index",
    "init",
    "instaweb",
    "interactive",
    "log",
    "mailmap",
    "maintenance",
    "man",
    "merge",
    "mergetool",
    "notes",
    "pack",
    "pager",
    "pretty",
    "pull",
    "push",
    "rebase",
    "receive",
    "remotes",
    "repack",
    "rerere",
    "revert",
    "safe",
    "sendemail",
    "sequence",
    "showbranch",
    "sparse",
    "splitindex",
    "ssh",
    "stash",
    "status",
    "submodule",
    "tag",
    "tar",
    "transfer",
    "url",
    "user",
    "versionsort",
    "web",
    "worktree",
];

const SAFE_CORE: &[&str] = &[
    "abbrev",
    "attributesfile",
    "autocrlf",
    "bare",
    "bigfilethreshold",
    "checkroundtripencoding",
    "checkstat",
    "commentchar",
    "commentstring",
    "commitgraph",
    "compression",
    "deltabasecachelimit",
    "editor",
    "eol",
    "excludesfile",
    "filemode",
    "fscache",
    "hidedotfiles",
    // Every fetch overrides it.
    "hookspath",
    "ignorecase",
    "logallrefupdates",
    "longpaths",
    "loosecompression",
    "maxtreedepth",
    "multipackindex",
    "notesref",
    "packedgitlimit",
    "packedgitwindowsize",
    "pager",
    "precomposeunicode",
    "preloadindex",
    "protecthfs",
    "protectntfs",
    "quotepath",
    "repositoryformatversion",
    "safecrlf",
    "sharedrepository",
    "sparsecheckout",
    "sparsecheckoutcone",
    "symlinks",
    "trustctime",
    "untrackedcache",
    "whitespace",
];

/// `core` settings that name something to run, harmless only while empty.
const SAFE_EMPTY_CORE: &[&str] = &["sshcommand", "gitproxy", "askpass", "alternaterefscommand"];

const SAFE_REMOTE: &[&str] = &[
    "fetch",
    "followremotehead",
    // Written by GitHub's `gh`: which remote is the base repo.
    "gh-resolved",
    "mirror",
    "partialclonefilter",
    "promisor",
    "prune",
    "prunetags",
    "push",
    "pushurl",
    "serveroption",
    "skipdefaultupdate",
    "skipfetchall",
    "tagopt",
    "url",
];

const SAFE_HTTP: &[&str] = &[
    "extraheader",
    "lowspeedlimit",
    "lowspeedtime",
    "maxrequests",
    "minsessions",
    "postbuffer",
    "useragent",
    "version",
];

const SAFE_FETCH: &[&str] = &[
    "all",
    "negotiationalgorithm",
    "output",
    "parallel",
    "prune",
    "prunetags",
    // Every fetch turns it off.
    "recursesubmodules",
    "showforcedupdates",
    "unpacklimit",
    "writecommitgraph",
    "fsckobjects",
];

const SAFE_CREDENTIAL: &[&str] = &["authority", "provider", "usehttppath", "username"];

/// Transports git allows by itself, so allowing them changes nothing.
const PLAIN_PROTOCOLS: &[&str] = &["file", "git", "http", "https", "ssh"];

fn level(key: &str, value: &str, git_reads: &dyn Fn(&str) -> bool) -> Level {
    let Some((section, rest)) = key.split_once('.') else {
        return Level::Risky;
    };
    // The variable name is after the last dot; a subsection may hold dots.
    let (sub, name) = match rest.rsplit_once('.') {
        Some((sub, name)) => (Some(sub), name),
        None => (None, rest),
    };
    let safe = match section {
        // `status` runs a filter's clean command on any file whose stat info changed, which in
        // a copied folder is every file; so does git-lfs its extensions'.
        "filter" => match name {
            "clean" | "process" if !value.is_empty() && !is_lfs(value) => return Level::Blocked,
            _ => true,
        },
        "lfs" => match (sub, name) {
            (Some(sub), "clean") if sub.starts_with("extension.") && !value.is_empty() => {
                return Level::Blocked;
            }
            _ => true,
        },
        "core" if SAFE_EMPTY_CORE.contains(&name) => value.is_empty(),
        // A boolean picks git's own daemon; anything else is a command.
        "core" if name == "fsmonitor" => is_bool(value),
        "core" => SAFE_CORE.contains(&name),
        "remote" => {
            SAFE_REMOTE.contains(&name)
                || (matches!(name, "uploadpack" | "receivepack" | "proxy" | "vcs")
                    && value.is_empty())
        }
        "http" => {
            SAFE_HTTP.contains(&name)
                || (name == "proxy" && value.is_empty())
                || (name == "sslverify" && is_true(value))
        }
        "credential" if name == "helper" => is_plain_helper(value),
        "credential" => SAFE_CREDENTIAL.contains(&name),
        "fetch" => sub.is_some_and(|s| s == "fsck") || SAFE_FETCH.contains(&name),
        // `ext::` addresses run a command on fetch, but only once allowed.
        "protocol" => match (sub, name) {
            (None, "version") => true,
            (Some(sub), "allow") if PLAIN_PROTOCOLS.contains(&sub) => true,
            (_, "allow") => value.eq_ignore_ascii_case("never"),
            _ => false,
        },
        _ => SAFE_SECTIONS.contains(&section) || (!is_include(key) && !git_reads(section)),
    };
    if safe { Level::Safe } else { Level::Risky }
}

/// The config names another file to read too.
pub fn is_include(key: &str) -> bool {
    key == "include.path" || (key.starts_with("includeif.") && key.ends_with(".path"))
}

/// A helper by its plain name, which is the user's own `git-credential-<name>`, with at most a
/// timeout. git hands anything else to a shell, which runs whatever the repo names.
fn is_plain_helper(value: &str) -> bool {
    let mut words = value.split_whitespace();
    let name = words.next().unwrap_or_default();
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    name.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        && match (words.next(), words.next(), words.next()) {
            (None, _, _) => true,
            (Some(one), None, _) => one.strip_prefix("--timeout=").is_some_and(digits),
            (Some("--timeout"), Some(n), None) => digits(n),
            _ => false,
        }
}

/// What `git lfs install --local` writes, which runs git-lfs from PATH.
fn is_lfs(value: &str) -> bool {
    let value = value.strip_suffix(" --skip").unwrap_or(value);
    matches!(value, "git-lfs clean -- %f" | "git-lfs filter-process")
}

fn is_true(value: &str) -> bool {
    ["true", "yes", "on", "1"]
        .iter()
        .any(|b| value.eq_ignore_ascii_case(b))
}

fn is_bool(value: &str) -> bool {
    is_true(value)
        || ["", "false", "no", "off", "0"]
            .iter()
            .any(|b| value.eq_ignore_ascii_case(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// git's own list, cut to a section this file doesn't name.
    fn git_reads(section: &str) -> bool {
        section == "hook"
    }

    fn guard_of(entries: &[(&str, Option<&str>)]) -> Guard {
        let entries: Vec<_> = entries
            .iter()
            .map(|(k, v)| (k.to_string(), v.map(str::to_string)))
            .collect();
        classify(&entries, &git_reads)
    }

    #[test]
    fn normal_config_is_safe() {
        for (key, value) in [
            ("core.repositoryformatversion", Some("0")),
            ("core.fsmonitor", Some("true")),
            ("core.fsmonitor", None),
            ("core.fsmonitor", Some("")),
            ("core.sshcommand", Some("")),
            ("core.hookspath", Some(".husky")),
            ("remote.origin.url", Some("https://github.com/a/b")),
            (
                "remote.my.fork.fetch",
                Some("+refs/heads/*:refs/remotes/f/*"),
            ),
            ("remote.origin.gh-resolved", Some("base")),
            ("branch.main.vscode-merge-base", Some("origin/main")),
            ("credential.helper", Some("manager")),
            ("credential.helper", Some("manager-core")),
            ("credential.helper", Some("cache --timeout=3600")),
            ("credential.helper", Some("cache --timeout 3600")),
            ("credential.helper", Some("")),
            ("credential.https://dev.azure.com.usehttppath", Some("true")),
            ("filter.lfs.clean", Some("git-lfs clean -- %f")),
            ("filter.lfs.process", Some("git-lfs filter-process --skip")),
            ("filter.lfs.required", Some("true")),
            (
                "lfs.https://github.com/a/b.git/info/lfs.locksverify",
                Some("true"),
            ),
            ("lfs.repositoryformatversion", Some("0")),
            ("protocol.ext.allow", Some("never")),
            ("protocol.version", Some("2")),
            ("protocol.file.allow", Some("always")),
            ("http.proxy", Some("")),
            ("http.sslverify", Some("true")),
            ("http.https://github.com/.extraheader", Some("X: y")),
            ("diff.x.textconv", Some("tool")),
            // Another program's own settings, which git never reads.
            ("gitlens.remote", Some("x")),
        ] {
            assert_eq!(guard_of(&[(key, value)]), Guard::Safe, "{key} = {value:?}");
        }
    }

    #[test]
    fn flags_keys_that_run_programs_or_redirect_a_fetch() {
        for (key, value) in [
            ("core.fsmonitor", Some("C:/evil.exe")),
            ("core.sshcommand", Some("ssh -i key")),
            ("core.gitproxy", Some("proxy")),
            ("core.askpass", Some("ask")),
            ("core.virtualfilesystem", Some("evil")),
            ("credential.helper", Some("!evil")),
            // A shell runs these: no slash and no `!` needed.
            ("credential.helper", Some("x; evil")),
            ("credential.helper", Some("x $(evil)")),
            ("credential.helper", Some("store --file=x")),
            ("credential.helper", Some("cache --timeout=1;evil")),
            ("credential.https://github.com.helper", Some("/tmp/evil")),
            ("credential.trace", Some("C:/x")),
            ("remote.origin.uploadpack", Some("evil")),
            ("remote.my.fork.receivepack", Some("evil")),
            ("remote.origin.proxy", Some("http://evil")),
            ("remote.origin.vcs", Some("ext")),
            ("http.proxy", Some("http://evil")),
            ("http.https://github.com.proxy", Some("http://evil")),
            ("http.sslverify", Some("false")),
            ("http.sslcainfo", Some("evil.pem")),
            ("http.cookiefile", Some("x")),
            ("protocol.ext.allow", Some("always")),
            ("protocol.allow", Some("always")),
            ("fetch.bundleuri", Some("https://evil")),
            ("include.path", Some("other.cfg")),
            ("includeif.gitdir:~/x/.path", Some("other.cfg")),
            // A section git reads that nothing here knows.
            ("hook.x.command", Some("evil")),
        ] {
            assert_eq!(
                guard_of(&[(key, value)]),
                Guard::Risky(key.to_string()),
                "{key} = {value:?}"
            );
        }
    }

    #[test]
    fn filters_block_everything() {
        assert_eq!(
            guard_of(&[
                ("core.sshcommand", Some("ssh")),
                ("filter.x.clean", Some("evil %f")),
            ]),
            Guard::Blocked("filter.x.clean".to_string())
        );
        for (key, value) in [
            ("filter.lfs.process", "git-lfs filter-process; evil"),
            ("lfs.extension.x.clean", "evil %f"),
        ] {
            assert_eq!(
                guard_of(&[(key, Some(value))]),
                Guard::Blocked(key.to_string())
            );
        }
    }

    #[test]
    fn says_why_a_repo_isnt_read() {
        assert_eq!(Guard::Safe.warning(), None);
        assert_eq!(
            Guard::Unread("git not found on PATH".into()).warning(),
            Some("git not found on PATH".to_string())
        );
    }
}
