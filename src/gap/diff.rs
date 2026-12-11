use std::{
    collections::BTreeMap,
    error::Error,
    ops::Range,
    path::Path,
    process::{Command, Stdio},
};

use super::Mutant;

type Failure = Box<dyn Error>;

enum ChangedLines {
    Untracked,
    Tracked(Vec<Range<usize>>),
}

pub(super) struct DiffScope {
    commit: String,
    files: BTreeMap<String, ChangedLines>,
}

impl DiffScope {
    pub(super) fn load<'a>(
        workspace: &Path,
        revision: &str,
        files: impl IntoIterator<Item = &'a str>,
    ) -> Result<Self, Failure> {
        let object = format!("{revision}^{{commit}}");
        let resolved = git(
            workspace,
            &["rev-parse", "--verify", "--end-of-options", &object],
            &format!("resolve --diff-base {revision:?} as a commit"),
        )?;
        let commit = std::str::from_utf8(&resolved)?.trim_end();
        if !matches!(commit.len(), 40 | 64) || !commit.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(
                format!("Git returned an invalid commit ID for --diff-base {revision:?}").into(),
            );
        }
        let files = files
            .into_iter()
            .map(|file| Ok((file.to_owned(), diff_lines(workspace, commit, file)?)))
            .collect::<Result<_, Failure>>()?;
        Ok(Self {
            commit: commit.to_owned(),
            files,
        })
    }

    pub(super) fn commit(&self) -> &str {
        &self.commit
    }

    pub(super) fn includes(&self, mutant: &Mutant) -> bool {
        match self.files.get(&mutant.file) {
            Some(ChangedLines::Untracked) => true,
            Some(ChangedLines::Tracked(ranges)) => ranges.iter().any(|range| {
                mutant.span.start.line < range.end && mutant.span.end.line >= range.start
            }),
            None => false,
        }
    }
}

fn diff_lines(workspace: &Path, commit: &str, file: &str) -> Result<ChangedLines, Failure> {
    let tracked = git(
        workspace,
        &["ls-files", "-z", "--", file],
        &format!("check Git index for {file:?}"),
    )?;
    if tracked.is_empty() {
        return Ok(ChangedLines::Untracked);
    }

    let diff = git(
        workspace,
        &[
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--text",
            "-U0",
            "--inter-hunk-context=0",
            "--output-indicator-new=+",
            "--output-indicator-old=-",
            "--output-indicator-context= ",
            commit,
            "--",
            file,
        ],
        &format!("diff {file:?} against {commit}"),
    )?;
    let mut ranges = Vec::new();
    for line in diff.split(|byte| *byte == b'\n') {
        if line.starts_with(b"@@ -") {
            let header = std::str::from_utf8(line)?;
            let range = current_range(header)
                .ok_or_else(|| format!("invalid Git hunk header for {file:?}: {header:?}"))?;
            if !range.is_empty() {
                ranges.push(range);
            }
        }
    }
    Ok(ChangedLines::Tracked(ranges))
}

fn current_range(header: &str) -> Option<Range<usize>> {
    let (_, current) = header.split_once(" +")?;
    let (hunk, _) = current.split_once(" @@")?;
    let (start, count) = hunk.split_once(',').unwrap_or((hunk, "1"));
    let start = start.parse::<usize>().ok()?;
    let count = count.parse::<usize>().ok()?;
    if start == 0 && count != 0 {
        return None;
    }
    Some(start..start.checked_add(count)?)
}

fn git(workspace: &Path, args: &[&str], operation: &str) -> Result<Vec<u8>, Failure> {
    let output = Command::new("git")
        .arg("--literal-pathspecs")
        .args(args)
        // GIT_DIFF_OPTS takes precedence over the explicit zero-context option.
        .env_remove("GIT_DIFF_OPTS")
        .current_dir(workspace)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("{operation}: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "{operation}: git exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim(),
        )
        .into());
    }
    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;
    use crate::gap::{Position, Span};

    fn repo(files: &[(&str, &str)]) -> TempDir {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path();
        git(path, &["init", "--quiet"], "init test repo").unwrap();
        for (file, contents) in files {
            fs::write(path.join(file), contents).unwrap();
        }
        git(path, &["add", "--all"], "stage test files").unwrap();
        git(
            path,
            &[
                "-c",
                "user.name=Tenkei Test",
                "-c",
                "user.email=tenkei-test@example.org",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=",
                "commit",
                "--quiet",
                "-m",
                "test baseline",
            ],
            "commit test files",
        )
        .unwrap();
        directory
    }

    fn mutant(file: &str, start: usize, end: usize) -> Mutant {
        Mutant {
            file: file.into(),
            span: Span {
                start: Position {
                    line: start,
                    column: 1,
                },
                end: Position {
                    line: end,
                    column: 2,
                },
            },
            package: String::new(),
            name: String::new(),
            replacement: String::new(),
            genre: String::new(),
        }
    }

    #[test]
    fn intersects_staged_and_unstaged_changes_but_excludes_context_and_deletions() {
        let dir = repo(&[("code.rs", "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\n")]);
        git(
            dir.path(),
            &["config", "diff.interHunkContext", "20"],
            "configure Git hunk context",
        )
        .unwrap();
        let file = dir.path().join("code.rs");
        fs::write(&file, "a\nB\nc\nd\ne\nf\ng\nh\ni\nj\n").unwrap();
        git(dir.path(), &["add", "code.rs"], "stage changed line").unwrap();
        fs::write(&file, "a\nB\nc\nd\ne\nf\nG\nextra\nh\nj\n").unwrap();

        let scope = DiffScope::load(dir.path(), "HEAD", ["code.rs"]).unwrap();
        let rev = git(dir.path(), &["rev-parse", "HEAD"], "read test commit").unwrap();
        assert_eq!(scope.commit(), std::str::from_utf8(&rev).unwrap().trim());
        assert!(scope.includes(&mutant("code.rs", 1, 2)));
        assert!(scope.includes(&mutant("code.rs", 6, 9)));
        assert!(scope.includes(&mutant("code.rs", 8, 8)));
        assert!(!scope.includes(&mutant("code.rs", 3, 6)));
        assert!(!scope.includes(&mutant("code.rs", 9, 10)));
        assert!(!scope.includes(&mutant("other.rs", 2, 2)));
    }

    #[test]
    fn keeps_paths_literal_and_includes_untracked_sources() {
        let dir = repo(&[
            ("code[1].rs", "old\n"),
            ("code1.rs", "old\n"),
            ("new2.rs", "old\n"),
        ]);
        fs::write(dir.path().join("code1.rs"), "changed\n").unwrap();
        fs::write(dir.path().join("new[2].rs"), "new\nnew\n").unwrap();
        let scope = DiffScope::load(dir.path(), "HEAD", ["code[1].rs", "new[2].rs"]).unwrap();
        assert!(!scope.includes(&mutant("code[1].rs", 1, 1)));
        assert!(scope.includes(&mutant("new[2].rs", 2, 2)));
    }

    #[test]
    fn refuses_missing_revisions_and_git_options_as_revisions() {
        let dir = repo(&[("code.rs", "source\n")]);
        for revision in ["testing-unknown-revision", "--git-dir=ignored"] {
            let error = DiffScope::load(dir.path(), revision, ["code.rs"])
                .err()
                .unwrap()
                .to_string();
            assert!(error.contains("resolve --diff-base"), "{error}");
            assert!(error.contains(revision), "{error}");
        }
    }
}
