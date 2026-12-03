//! A repo's state in words, as the PC's panel and the phone both write it (`⬆2 ⬇1 diverged
//! dirty`, `✓ current`), and whether it's in sync.

/// How an error starts when a repo's `.git/config` could run a program: shown as a warning.
pub const WARNING: &str = "unsafe .git/config";

/// The colour a repo's state takes: its icon, its name's text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tone {
    /// Nothing to do.
    Synced,
    /// Work that is only here: uncommitted, unpushed, or no upstream.
    Local,
    /// Needs a pull or a look: behind, diverged, a half-done operation or an error.
    Attention,
}

impl Tone {
    /// Its colour's name, also stable for file names.
    pub fn name(self) -> &'static str {
        match self {
            Self::Synced => "green",
            Self::Local => "amber",
            Self::Attention => "red",
        }
    }
}

/// What the words are made from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State<'a> {
    pub ahead: u32,
    pub behind: u32,
    pub dirty: bool,
    pub has_upstream: bool,
    /// What failed, a fetch included: shown instead of the rest.
    pub error: Option<&'a str>,
    /// A rebase, merge, cherry-pick, revert or bisect left half done, such as `rebasing 3/7`.
    pub operation: Option<&'a str>,
    /// HEAD isn't on a branch: its short commit id.
    pub detached: Option<&'a str>,
    /// Other local branches with commits no remote has, by name.
    pub unpushed: Vec<&'a str>,
    pub stashes: u32,
}

impl State<'_> {
    pub fn is_synced(&self) -> bool {
        self.error.is_none()
            && self.has_upstream
            && !self.dirty
            && self.ahead == 0
            && self.behind == 0
            && self.operation.is_none()
            && self.unpushed.is_empty()
    }

    /// The most urgent thing about it, as a colour: an error or a half-done operation, then
    /// anything that needs a pull, then a push or a commit.
    pub fn tone(&self) -> Tone {
        if self.error.is_some() || self.operation.is_some() || self.behind > 0 {
            Tone::Attention
        } else if self.ahead > 0 || !self.unpushed.is_empty() || self.dirty || !self.has_upstream {
            Tone::Local
        } else {
            Tone::Synced
        }
    }

    /// Short text for the other branches' unpushed work, such as `wip unpushed` or
    /// `3 branches unpushed`; empty when there is none.
    pub fn unpushed_text(&self) -> String {
        match self.unpushed.as_slice() {
            [] => String::new(),
            [name] => format!("{name} unpushed"),
            more => format!("{} branches unpushed", more.len()),
        }
    }

    /// Short text such as `⬆2 ⬇1 diverged dirty` or `✓ current`.
    pub fn label(&self) -> String {
        if let Some(error) = self.error {
            let first = error.lines().next().unwrap_or_default();
            if error.starts_with(WARNING) {
                return format!("⚠ {first}");
            }
            return format!("error: {first}");
        }
        let mut parts = Vec::new();
        if let Some(op) = self.operation {
            parts.push(op.to_string());
        } else if let Some(oid) = self.detached {
            parts.push(format!("detached at {oid}"));
        } else if !self.has_upstream {
            parts.push("no upstream".to_string());
        }
        if self.ahead > 0 {
            parts.push(format!("⬆{}", self.ahead));
        }
        if self.behind > 0 {
            parts.push(format!("⬇{}", self.behind));
        }
        if self.ahead > 0 && self.behind > 0 {
            parts.push("diverged".to_string());
        }
        if self.dirty {
            parts.push("dirty".to_string());
        }
        if !self.unpushed.is_empty() {
            parts.push(self.unpushed_text());
        }
        let stashed = (self.stashes > 0).then(|| format!("{} stashed", self.stashes));
        if parts.is_empty() {
            return match stashed {
                Some(stashed) => format!("✓ current, {stashed}"),
                None => "✓ current".to_string(),
            };
        }
        parts.extend(stashed);
        parts.join(" ")
    }
}
