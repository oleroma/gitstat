//! A repo's commits and refs as the tree needs them, read by the PC from git and by the phone
//! from GitHub or its clones.

use crate::who::Who;
use std::collections::HashMap;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Commit {
    pub id: String,
    /// First parent first; empty for a root commit.
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    /// What made it, as far as its author and trailers say.
    pub who: Who,
    /// The agent's session page, a link checked by [`crate::who::session_link`].
    pub session: Option<String>,
    /// Author time, Unix seconds.
    pub time: i64,
    pub subject: String,
    /// The whole message, when the history came with it (GitHub's does);
    /// empty for a clone's commits, whose message is read on hover.
    pub message: String,
}

impl Commit {
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn short(&self) -> &str {
        &self.id[..self.id.len().min(7)]
    }

    pub fn is_merge(&self) -> bool {
        self.parents.len() > 1
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Ref {
    Local(String),
    /// `origin/main`, without `refs/remotes/`.
    Remote(String),
    Tag(String),
}

impl Ref {
    pub fn name(&self) -> &str {
        match self {
            Ref::Local(n) | Ref::Remote(n) | Ref::Tag(n) => n,
        }
    }
}

/// Every branch and tag, by the commit it points at.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Refs {
    by_commit: HashMap<String, Vec<Ref>>,
    /// The other way round, so `tip` needn't scan every ref.
    tips: HashMap<Ref, String>,
    /// The commit HEAD points at; `None` in a repo with no commits.
    pub head: Option<String>,
    /// The branch HEAD is on; `None` when detached.
    pub head_branch: Option<String>,
}

impl Refs {
    pub fn insert(&mut self, id: &str, r: Ref) {
        self.tips.insert(r.clone(), id.to_string());
        self.by_commit.entry(id.to_string()).or_default().push(r);
    }

    pub fn at(&self, id: &str) -> &[Ref] {
        self.by_commit.get(id).map_or(&[], Vec::as_slice)
    }

    pub fn is_head(&self, id: &str) -> bool {
        self.head.as_deref() == Some(id)
    }

    /// The commit a branch or tag points at.
    pub fn tip(&self, r: &Ref) -> Option<&str> {
        self.tips.get(r).map(String::as_str)
    }

    pub fn all(&self) -> impl Iterator<Item = &Ref> {
        self.tips.keys()
    }

    /// Where each ref that differs in `new` pointed and points now, HEAD
    /// included; `None` for a ref that is gone or not there yet.
    pub fn moved<'a>(
        &'a self,
        new: &'a Refs,
    ) -> impl Iterator<Item = (Option<&'a str>, Option<&'a str>)> {
        let gone_or_moved = self
            .tips
            .iter()
            .filter(|(r, id)| new.tips.get(*r) != Some(*id))
            .map(|(r, id)| (Some(id.as_str()), new.tip(r)));
        let added = new
            .tips
            .iter()
            .filter(|(r, _)| !self.tips.contains_key(*r))
            .map(|(_, id)| (None, Some(id.as_str())));
        let head = (self.head != new.head).then_some((self.head.as_deref(), new.head.as_deref()));
        gone_or_moved.chain(added).chain(head)
    }
}
