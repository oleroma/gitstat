//! Two branches changing the same lines, seen before either is merged.

use crate::flags::is_generated;

/// Pairs worth a trial merge: those that both changed a file, lock and generated files aside
/// (they always clash and never mean anything). Places in `changed`, lower first, with the files.
pub fn pairs(changed: &[Vec<String>]) -> Vec<(usize, usize, Vec<String>)> {
    let shared = |a: usize, b: usize| -> Vec<String> {
        let mine = changed[a].iter().filter(|f| !is_generated(f));
        mine.filter(|f| changed[b].contains(f)).cloned().collect()
    };
    (0..changed.len())
        .flat_map(|a| (a + 1..changed.len()).map(move |b| (a, b)))
        .map(|(a, b)| (a, b, shared(a, b)))
        .filter(|(.., files)| !files.is_empty())
        .collect()
}

/// The files in conflict, from `git merge-tree --write-tree --name-only --no-messages -z`: the
/// tree, then each file once per line of it, all ending in a NUL. `None` when that isn't it.
pub fn conflicts(out: &str) -> Option<Vec<String>> {
    let mut fields = out.split('\0');
    let tree = fields.next()?;
    if tree.len() < 40 || !tree.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut files: Vec<String> = fields
        .take_while(|f| !f.is_empty())
        .filter(|f| !is_generated(f))
        .map(str::to_string)
        .collect();
    files.dedup();
    Some(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(list: &[&str]) -> Vec<String> {
        list.iter().map(|f| f.to_string()).collect()
    }

    #[test]
    fn pairs_share_a_file_that_isnt_generated() {
        let changed = [
            files(&["a.rs", "Cargo.lock", "web/x.min.js"]),
            files(&["Cargo.lock", "web/x.min.js"]),
            files(&["b.rs", "a.rs"]),
        ];
        assert_eq!(pairs(&changed), [(0, 2, files(&["a.rs"]))]);
        assert!(pairs(&[]).is_empty());
    }

    #[test]
    fn reads_the_merge_trees_answer() {
        let tree = "f8ad12335c51ba668429ecb3b9dc7478ea85f39d";
        assert_eq!(conflicts(&format!("{tree}\0")), Some(vec![]));
        assert_eq!(
            conflicts(&format!("{tree}\0a b.rs\0Cargo.lock\0ü.rs\0\0more\0")),
            Some(files(&["a b.rs", "ü.rs"]))
        );
        assert_eq!(conflicts("fatal: no\0"), None);
        assert_eq!(conflicts(""), None);
    }
}
