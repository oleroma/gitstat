//! Who made a commit, from its author and trailers. Everything here is text anyone who can push
//! can write: it only picks words and colours, and the one link it gives is checked whole.

/// Where a Claude Code session's page is; nothing else is ever opened from a commit.
const SESSION: &str = "https://claude.ai/code/session_";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Who {
    /// A coding agent, by its session link, its co-author line or its address.
    Agent,
    /// An app: GitHub names them `dependabot[bot]`.
    Bot,
    #[default]
    Person,
}

impl Who {
    /// `session` is a link [`session_link`] let through. It comes first, since an agent working
    /// here commits under your own name.
    pub fn of(author: &str, email: &str, coauthors: &str, session: Option<&str>) -> Who {
        let claude = |s: &str| {
            let s = s.trim().to_ascii_lowercase();
            s == "claude"
                || s.starts_with("claude ")
                || s.starts_with("claude[bot]")
                || s.ends_with("<noreply@anthropic.com>")
        };
        let agent = session.is_some()
            || coauthors.split(',').any(claude)
            || email.eq_ignore_ascii_case("noreply@anthropic.com")
            || author == "claude[bot]";
        match agent {
            true => Who::Agent,
            false if author.trim().ends_with("[bot]") => Who::Bot,
            false => Who::Person,
        }
    }
}

/// `text` as a session's page, only when it is exactly
/// `https://claude.ai/code/session_` followed by letters and digits.
pub fn session_link(text: &str) -> Option<String> {
    let id = text.strip_prefix(SESSION)?;
    let plain = (1..=128).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric());
    plain.then(|| text.to_string())
}

/// The first good session link of several joined with commas, as `git log`'s format joins them.
pub fn first_session(joined: &str) -> Option<String> {
    joined.split(',').find_map(|s| session_link(s.trim()))
}

/// A whole message's session links and co-authors, each joined with commas, as `git log`'s format
/// gives them: for histories that come from GitHub. Trailers are in the last paragraph only.
pub fn trailers(message: &str) -> (String, String) {
    let last: Vec<&str> = message
        .trim_end()
        .lines()
        .rev()
        .take_while(|l| !l.trim().is_empty())
        .collect();
    // A message of one paragraph has a subject and no trailers.
    if last.len() == message.trim().lines().count() {
        return Default::default();
    }
    let values = |key: &str| {
        let of_key = |l: &&str| {
            let (k, v) = l.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case(key)
                .then(|| v.trim().to_string())
        };
        let found: Vec<String> = last.iter().rev().filter_map(of_key).collect();
        found.join(",")
    };
    (values("Claude-Session"), values("Co-Authored-By"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_agents_bots_and_people_apart() {
        let link = session_link("https://claude.ai/code/session_01Ab");
        let of = |a, e, c, s: Option<&String>| Who::of(a, e, c, s.map(String::as_str));
        assert_eq!(of("Olex", "o@x", "", link.as_ref()), Who::Agent);
        let co = "Ann <a@x>,Claude Opus <noreply@anthropic.com>";
        assert_eq!(of("Olex", "o@x", co, None), Who::Agent);
        assert_eq!(of("x", "noreply@anthropic.com", "", None), Who::Agent);
        assert_eq!(of("claude[bot]", "", "", None), Who::Agent);
        assert_eq!(of("dependabot[bot]", "", "", None), Who::Bot);
        assert_eq!(of("Olex", "o@x", "Claudette <c@x>", None), Who::Person);
        // An old git prints a format it doesn't know as it is.
        assert_eq!(
            of("Olex", "o@x", "%(trailers:key=Claude-Session)", None),
            Who::Person
        );
    }

    #[test]
    fn opens_only_a_session_page() {
        let ok = "https://claude.ai/code/session_01Xr2sCV";
        assert_eq!(session_link(ok).as_deref(), Some(ok));
        for bad in [
            "",
            "https://claude.ai/code/session_",
            "https://claude.ai/code/session_x?y",
            "https://claude.ai/code/session_x/..",
            "https://claude.ai/code/session_x y",
            "https://claude.ai/code/session_x\n",
            " https://claude.ai/code/session_x",
            "https://claude.ai.evil.com/code/session_x",
            "https://claude.ai@evil.com/code/session_x",
            "http://claude.ai/code/session_x",
            "HTTPS://claude.ai/code/session_x",
            "javascript:alert(1)",
            "https://claude.ai/code/session_ä",
        ] {
            assert_eq!(session_link(bad), None, "{bad:?}");
        }
        assert_eq!(first_session(&format!("junk, {ok}")).as_deref(), Some(ok));
    }

    #[test]
    fn reads_trailers_from_the_last_paragraph() {
        let m = "Fix\n\nClaude-Session: early\n\nCo-Authored-By: Claude <c>\nco-authored-by: B <b>\n\
                 Claude-Session: https://claude.ai/code/session_1\n";
        let (sessions, coauthors) = trailers(m);
        assert_eq!(sessions, "https://claude.ai/code/session_1");
        assert_eq!(coauthors, "Claude <c>,B <b>");
        assert_eq!(trailers("Claude-Session: x"), Default::default());
        assert_eq!(trailers(""), Default::default());
    }
}
