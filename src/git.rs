//! Git plumbing for the change: the work tree, the merge base, and the changed
//! paths. Ports tsrefactor's `git.ts` (gorefactor's `changectx/git.go` and
//! `analyzer/gitenv.go`): the same commands and the same environment scrub.

use std::collections::BTreeMap;
use std::process::Command;

/// The repository-locating variables git exports to hook processes. Inherited
/// by a child process they redirect every diff and rev-parse run in another
/// directory back at the hook's repository.
pub const GIT_REPO_ENV_VARS: [&str; 8] = [
    "GIT_DIR",
    "GIT_INDEX_FILE",
    "GIT_WORK_TREE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_PREFIX",
    "GIT_COMMON_DIR",
    "GIT_QUARANTINE_PATH",
];

/// Runs git against `root` via `-C` and returns its stdout. Stderr is folded
/// into the error so a caller reporting a note says what git said.
///
/// # Errors
/// git could not be started, or exited non-zero.
pub fn git_output(root: &str, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(root).args(args);
    for v in GIT_REPO_ENV_VARS {
        cmd.env_remove(v);
    }
    let out = cmd.output().map_err(|e| format!("git {}: {e}", args.join(" ")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let msg = if stderr.is_empty() { format!("exit {}", out.status) } else { stderr };
        return Err(format!("git {}: {msg}", args.join(" ")));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The top level of the work tree containing `dir`.
///
/// # Errors
/// `dir` is not inside a git work tree.
pub fn repo_root(dir: &str) -> Result<String, String> {
    Ok(git_output(dir, &["rev-parse", "--show-toplevel"])?.trim().to_string())
}

/// Resolves the point the change is measured from: the merge base of `reference`
/// and HEAD. A ref with no common ancestor, and a repository with no HEAD, fall
/// back to the ref itself so a first commit still produces an envelope.
///
/// # Errors
/// Neither the merge base nor the ref itself resolves to a commit.
pub fn merge_base(repo: &str, reference: &str) -> Result<String, String> {
    if let Ok(sha) = git_output(repo, &["merge-base", reference, "HEAD"]) {
        let sha = sha.trim();
        if !sha.is_empty() {
            return Ok(sha.to_string());
        }
    }
    Ok(git_output(repo, &["rev-parse", "--verify", &format!("{reference}^{{commit}}")])?.trim().to_string())
}

/// One path the diff reports, with the git status letter that produced it.
/// Untracked paths are reported as additions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// Repo-relative, forward slashes.
    pub path: String,
    pub status: String,
}

impl Change {
    pub fn is_deleted(&self) -> bool {
        self.status.starts_with('D')
    }
}

/// Every path that differs between `base` and the working tree, including files
/// git does not track yet, sorted by path. A failure to list the untracked
/// paths fails the call rather than returning a manifest that looks complete.
///
/// # Errors
/// Either git listing fails.
pub fn changed_files(repo: &str, base: &str) -> Result<Vec<Change>, String> {
    let tracked = git_output(repo, &["diff", "--name-status", "-z", base])?;
    let mut by_path: BTreeMap<String, Change> = BTreeMap::new();
    for c in parse_name_status(&tracked) {
        by_path.insert(c.path.clone(), c);
    }
    let untracked = git_output(repo, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    for p in split_nul(&untracked) {
        let path = to_slash(p);
        by_path.entry(path.clone()).or_insert_with(|| Change { path, status: "A".into() });
    }
    Ok(by_path.into_values().collect())
}

/// Reads the NUL-separated form of `git diff --name-status`. Rename and copy
/// records carry two paths; the second is where the code lives now.
pub fn parse_name_status(s: &str) -> Vec<Change> {
    let fields = split_nul(s);
    let mut out = Vec::new();
    let mut i = 0;
    while i < fields.len() {
        let status = fields[i];
        let want = if status.starts_with('R') || status.starts_with('C') { 2 } else { 1 };
        if i + want >= fields.len() {
            break;
        }
        out.push(Change { path: to_slash(fields[i + want]), status: status.to_string() });
        i += want + 1;
    }
    out
}

/// An inclusive 1-based span of lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct LineRange {
    pub start: u32,
    pub end: u32,
}

impl LineRange {
    pub const fn new(start: u32, end: u32) -> Self {
        Self { start, end }
    }

    /// How many lines past the first the span covers: the ranking key for caps.
    pub const fn extent(self) -> u32 {
        self.end - self.start
    }
}

fn diff_u0(repo: &str, base: &str, path: &str) -> Result<String, String> {
    git_output(repo, &["diff", "-U0", "--no-color", base, "--", path])
}

/// The working-tree line spans the diff touches in `path`. A hunk that only
/// deletes lines is reported as the single line the deletion sits after.
///
/// # Errors
/// git diff fails.
pub fn hunk_ranges(repo: &str, base: &str, path: &str) -> Result<Vec<LineRange>, String> {
    let out = diff_u0(repo, base, path)?;
    let ranges: Vec<LineRange> = out.lines().filter(|l| l.starts_with("@@")).filter_map(parse_hunk_header).collect();
    Ok(merge_ranges(&ranges))
}

/// Like `hunk_ranges`, but a line that changed only in white space is not
/// reported.
///
/// # Errors
/// git diff fails.
pub fn hunk_ranges_ignoring_space(repo: &str, base: &str, path: &str) -> Result<Vec<LineRange>, String> {
    let out = git_output(repo, &["diff", "-U0", "-w", "--no-color", base, "--", path])?;
    let ranges: Vec<LineRange> = out.lines().filter(|l| l.starts_with("@@")).filter_map(parse_hunk_header).collect();
    Ok(merge_ranges(&ranges))
}

/// The line each deleting hunk of `path` sits after: hunks that add nothing.
///
/// # Errors
/// git diff fails.
pub fn deletion_points(repo: &str, base: &str, path: &str) -> Result<Vec<u32>, String> {
    let out = diff_u0(repo, base, path)?;
    Ok(out
        .lines()
        .filter(|l| l.starts_with("@@"))
        .filter(|l| l.find('+').and_then(|i| start_count(&l[i + 1..], &[' ', '@'])).is_some_and(|(_, c)| c == 0))
        .filter_map(parse_hunk_header)
        .map(|r| r.start)
        .collect())
}

/// The base-side spans a diff deletes from `path`.
///
/// # Errors
/// git diff fails.
pub fn removed_ranges(repo: &str, base: &str, path: &str) -> Result<Vec<LineRange>, String> {
    let out = diff_u0(repo, base, path)?;
    let ranges: Vec<LineRange> =
        out.lines().filter(|l| l.starts_with("@@")).filter_map(parse_removed_hunk_header).collect();
    Ok(merge_ranges(&ranges))
}

/// A hunk's working-tree span paired with the span it replaced at base.
/// History walks base, so the `-L` span must be in base coordinates; the head
/// half locates the span for the reviewer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HunkSide {
    pub head: LineRange,
    pub base: LineRange,
}

/// Both halves of every hunk that has a base-side span.
///
/// # Errors
/// git diff fails.
pub fn hunk_sides(repo: &str, base: &str, path: &str) -> Result<Vec<HunkSide>, String> {
    let out = diff_u0(repo, base, path)?;
    Ok(out
        .lines()
        .filter(|l| l.starts_with("@@"))
        .filter_map(|l| Some(HunkSide { head: parse_hunk_header(l)?, base: parse_removed_hunk_header(l)? }))
        .collect())
}

/// Splits `start,count` from the text after a hunk sign, stopping at the first
/// of the given terminators.
fn start_count(rest: &str, terminators: &[char]) -> Option<(u32, u32)> {
    let end = rest.find(|c| terminators.contains(&c)).unwrap_or(rest.len());
    let field = &rest[..end];
    let (s, c) = field.split_once(',').map_or((field, None), |(s, c)| (s, Some(c)));
    let start = parse_decimal(s)?;
    let count = match c {
        Some(c) => parse_decimal(c)?,
        None => 1,
    };
    Some((start, count))
}

/// Reads the `+start,count` half of a unified diff hunk header.
pub fn parse_hunk_header(line: &str) -> Option<LineRange> {
    let i = line.find('+')?;
    let (start, count) = start_count(&line[i + 1..], &[' ', '@'])?;
    if count == 0 {
        let at = start.max(1);
        return Some(LineRange::new(at, at));
    }
    Some(LineRange::new(start, start + count - 1))
}

/// Reads the `-start,count` half. A count of zero means the hunk adds without
/// removing, and there is nothing deleted to trace.
pub fn parse_removed_hunk_header(line: &str) -> Option<LineRange> {
    let i = line.find('-')?;
    let (start, count) = start_count(&line[i + 1..], &[' ', '@', '+'])?;
    if start < 1 || count == 0 {
        return None;
    }
    Some(LineRange::new(start, start + count - 1))
}

/// The recent history of a line span, walked from `rev` (the base: a walk from
/// HEAD answers "why is this line here" with the commit under review), capped
/// at `max` revisions.
///
/// # Errors
/// git log fails.
pub fn log_line_history(repo: &str, rev: &str, path: &str, r: LineRange, max: u32) -> Result<String, String> {
    git_output(
        repo,
        &[
            "log",
            "--no-color",
            "--date=iso-strict",
            "-n",
            &max.to_string(),
            &format!("-L{},{}:{path}", r.start, r.end),
            rev,
        ],
    )
}

/// Sorts spans and folds overlapping or touching ones together.
pub fn merge_ranges(input: &[LineRange]) -> Vec<LineRange> {
    let mut sorted = input.to_vec();
    sorted.sort();
    let mut out: Vec<LineRange> = Vec::new();
    for r in sorted {
        if let Some(last) = out.last_mut()
            && r.start <= last.end + 1
        {
            last.end = last.end.max(r.end);
            continue;
        }
        out.push(r);
    }
    out
}

fn parse_decimal(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn split_nul(s: &str) -> Vec<&str> {
    s.split('\0').filter(|f| !f.is_empty()).collect()
}

fn to_slash(p: &str) -> String {
    p.replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hunk_headers() {
        assert_eq!(parse_hunk_header("@@ -1,2 +3,4 @@ fn x"), Some(LineRange::new(3, 6)));
        assert_eq!(parse_hunk_header("@@ -5 +7 @@"), Some(LineRange::new(7, 7)));
        assert_eq!(parse_hunk_header("@@ -5,2 +4,0 @@"), Some(LineRange::new(4, 4)));
        assert_eq!(parse_hunk_header("@@ -5,2 +0,0 @@"), Some(LineRange::new(1, 1)));
        assert_eq!(parse_removed_hunk_header("@@ -5,2 +4,0 @@"), Some(LineRange::new(5, 6)));
        assert_eq!(parse_removed_hunk_header("@@ -0,0 +1,3 @@"), None);
        assert_eq!(parse_removed_hunk_header("@@ -9 +9 @@"), Some(LineRange::new(9, 9)));
    }

    #[test]
    fn name_status_takes_the_new_side_of_a_rename() {
        let got = parse_name_status("M\0a.rs\0R100\0old.rs\0new.rs\0D\0gone.rs\0");
        let paths: Vec<_> = got.iter().map(|c| (c.status.as_str(), c.path.as_str())).collect();
        assert_eq!(paths, vec![("M", "a.rs"), ("R100", "new.rs"), ("D", "gone.rs")]);
    }

    #[test]
    fn merge_folds_touching_ranges() {
        let got =
            merge_ranges(&[LineRange::new(5, 6), LineRange::new(1, 2), LineRange::new(3, 4), LineRange::new(9, 9)]);
        assert_eq!(got, vec![LineRange::new(1, 6), LineRange::new(9, 9)]);
    }
}
