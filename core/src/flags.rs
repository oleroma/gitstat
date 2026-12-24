//! What a piece of work touched that is worth a look, from file names and line counts alone: they
//! say "look here", never "bad".

/// A worth-a-look fact about a run of commits or a branch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Flag {
    TestsRemoved,
    CiChanged,
    Dependencies,
    Big,
    StraightToMain,
    Rewritten,
}

impl Flag {
    pub fn words(self) -> &'static str {
        match self {
            Flag::TestsRemoved => "tests removed",
            Flag::CiChanged => "CI changed",
            Flag::Dependencies => "dependencies changed",
            Flag::Big => "big",
            Flag::StraightToMain => "straight to main",
            Flag::Rewritten => "rewritten",
        }
    }
}

/// Test lines gone, net, from which work says so.
const TEST_LINES: i64 = 20;
/// Over this many lines or files, work is big.
const BIG_LINES: u64 = 1_000;
const BIG_FILES: u64 = 30;

/// What commits touched, lock and generated files left out of the counts. Adds up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Touched {
    pub files: u32,
    pub added: u32,
    pub removed: u32,
    /// Test lines added less those removed.
    pub tests: i32,
    pub test_deleted: bool,
    pub ci: bool,
    pub manifest: bool,
}

impl Touched {
    /// Takes in one changed file.
    pub fn file(&mut self, path: &str, added: u32, removed: u32) {
        self.ci |= path.starts_with(".github/workflows/");
        self.manifest |= is_manifest(path) && added > 0;
        if is_generated(path) {
            return;
        }
        self.files += 1;
        self.added = self.added.saturating_add(added);
        self.removed = self.removed.saturating_add(removed);
        if is_test(path) {
            let net = i64::from(added) - i64::from(removed);
            self.tests = (i64::from(self.tests) + net) as i32;
        }
    }

    pub fn deleted(&mut self, path: &str) {
        self.test_deleted |= is_test(path);
    }

    pub fn add(&mut self, more: &Touched) {
        self.files = self.files.saturating_add(more.files);
        self.added = self.added.saturating_add(more.added);
        self.removed = self.removed.saturating_add(more.removed);
        self.tests = self.tests.saturating_add(more.tests);
        self.test_deleted |= more.test_deleted;
        self.ci |= more.ci;
        self.manifest |= more.manifest;
    }

    /// The flags of what was touched, most telling first.
    pub fn flags(&self) -> Vec<Flag> {
        let lines = u64::from(self.added) + u64::from(self.removed);
        let tests = self.test_deleted || i64::from(self.tests) <= -TEST_LINES;
        [
            (tests, Flag::TestsRemoved),
            (self.ci, Flag::CiChanged),
            (self.manifest, Flag::Dependencies),
            (
                lines > BIG_LINES || u64::from(self.files) > BIG_FILES,
                Flag::Big,
            ),
        ]
        .into_iter()
        .filter_map(|(on, f)| on.then_some(f))
        .collect()
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Lock files and minified ones: long, written by tools, and always in conflict.
pub fn is_generated(path: &str) -> bool {
    let name = file_name(path);
    let locks = [
        "Cargo.lock",
        "package-lock.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "bun.lock",
        "poetry.lock",
        "uv.lock",
        "composer.lock",
        "Gemfile.lock",
        "go.sum",
    ];
    locks.contains(&name) || name.ends_with(".min.js") || name.ends_with(".min.css")
}

fn is_manifest(path: &str) -> bool {
    let names = [
        "Cargo.toml",
        "package.json",
        "pyproject.toml",
        "requirements.txt",
        "go.mod",
        "Gemfile",
        "composer.json",
        "libs.versions.toml",
    ];
    names.contains(&file_name(path)) || path.ends_with(".csproj")
}

/// By the names tests go by: a `tests` folder, `x_test.go`, `test_x.py`, `x.spec.ts`, `XTest.kt`.
fn is_test(path: &str) -> bool {
    let name = file_name(path);
    let folder = path[..path.len() - name.len()]
        .split('/')
        .any(|d| ["test", "tests", "__tests__", "spec", "androidTest"].contains(&d));
    let stem = name.split_once('.').map_or(name, |(s, _)| s);
    folder
        || stem == "tests"
        || stem.starts_with("test_")
        || stem.ends_with("_test")
        || stem.ends_with("Test")
        || stem.ends_with("Tests")
        || name.contains(".test.")
        || name.contains(".spec.")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flags(files: &[(&str, u32, u32)]) -> Vec<Flag> {
        let mut t = Touched::default();
        files.iter().for_each(|(p, a, r)| t.file(p, *a, *r));
        t.flags()
    }

    #[test]
    fn each_flag_at_its_limit() {
        assert_eq!(flags(&[("tests/a.rs", 0, 19)]), []);
        assert_eq!(flags(&[("tests/a.rs", 0, 20)]), [Flag::TestsRemoved]);
        // Moved from one test file to another: nothing lost.
        assert_eq!(
            flags(&[("tests/a.rs", 0, 90), ("b.test.ts", 80, 0)]),
            [],
            "net"
        );
        assert_eq!(flags(&[("a.rs", 600, 400)]), []);
        assert_eq!(flags(&[("a.rs", 601, 400)]), [Flag::Big]);
        assert_eq!(flags(&[("Cargo.lock", 5000, 0)]), []);
        let many = |n| vec![("a.rs", 1, 0); n];
        assert_eq!(flags(&many(30)), []);
        assert_eq!(flags(&many(31)), [Flag::Big]);
        assert_eq!(
            flags(&[(".github/workflows/ci.yml", 1, 0)]),
            [Flag::CiChanged]
        );
        assert_eq!(flags(&[("web/package.json", 1, 1)]), [Flag::Dependencies]);
        assert_eq!(flags(&[("web/package.json", 0, 1)]), []);
        let mut t = Touched::default();
        t.deleted("src/a.rs");
        assert_eq!(t.flags(), []);
        t.deleted("src/a_test.go");
        assert_eq!(t.flags(), [Flag::TestsRemoved]);
        // Adding up two commits passes the limit neither does alone.
        let mut sum = Touched::default();
        let mut one = Touched::default();
        one.file("a.rs", 501, 0);
        sum.add(&one);
        sum.add(&one);
        assert_eq!(sum.flags(), [Flag::Big]);
    }

    #[test]
    fn knows_a_test_by_its_name() {
        for t in [
            "tests/x.rs",
            "a/__tests__/b.js",
            "src/git/tests.rs",
            "x_test.go",
            "test_x.py",
            "a/LoginTest.kt",
            "a.spec.ts",
        ] {
            assert!(is_test(t), "{t}");
        }
        for t in [
            "src/latest.rs",
            "contest.py",
            "attestation/a.rs",
            "test.md.d/x",
        ] {
            assert!(!is_test(t), "{t}");
        }
    }
}
