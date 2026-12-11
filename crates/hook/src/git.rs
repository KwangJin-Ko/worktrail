//! Git facts for a session.
//!
//! Two layers:
//! - Reading `.git` files directly (root, branch, HEAD commit). No process is started, so
//!   this works without a git binary and costs microseconds.
//! - Running the `git` binary for `status` and the list of new commits (Stop hook only),
//!   under a deadline. A missing binary, a timeout or any error degrades to "no data".

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use workspace_core::{Commit, GitStatusEntry};

/// Length of the abbreviated commit ids we record.
pub const SHA_LEN: usize = 10;
const MAX_STATUS_ENTRIES: usize = 200;
const MAX_COMMITS: usize = 30;

/// Walk up from `start` to the nearest directory that has a `.git` entry. Like git, the walk
/// does not go into a directory listed in `GIT_CEILING_DIRECTORIES` (or above it).
pub fn find_git_root(start: &Path) -> Option<PathBuf> {
    let ceilings: Vec<PathBuf> = std::env::var_os("GIT_CEILING_DIRECTORIES")
        .map(|v| std::env::split_paths(&v).filter(|p| !p.as_os_str().is_empty()).collect())
        .unwrap_or_default();
    let mut dir = Some(start);
    while let Some(d) = dir {
        if d != start && ceilings.iter().any(|c| c == d) {
            return None;
        }
        if d.join(".git").exists() {
            return Some(d.to_path_buf());
        }
        dir = d.parent();
    }
    None
}

/// Branch and HEAD commit of a working tree; `sha` is abbreviated to [`SHA_LEN`] characters.
pub use workspace_core::hook_event_mapping::Head;

fn is_hex_sha(s: &str) -> bool {
    (s.len() == 40 || s.len() == 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn short(sha: &str) -> String {
    sha.chars().take(SHA_LEN).collect()
}

fn read_trimmed(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
}

/// The git directory of a working tree: `.git` itself, or the target of a `.git` file
/// (`gitdir: <path>`, used by worktrees and submodules).
fn git_dir(root: &Path) -> Option<PathBuf> {
    let dot = root.join(".git");
    let meta = std::fs::metadata(&dot).ok()?;
    if meta.is_dir() {
        return Some(dot);
    }
    let text = read_trimmed(&dot)?;
    let target = text.strip_prefix("gitdir:")?.trim();
    let p = Path::new(target);
    Some(if p.is_absolute() {
        p.to_path_buf()
    } else {
        root.join(p)
    })
}

/// Read branch and HEAD commit from the files in `.git`. Returns an empty [`Head`] when
/// `root` is not a git working tree or uses a ref storage we cannot read (reftable).
pub fn read_head(root: &Path) -> Head {
    let Some(git_dir) = git_dir(root) else {
        return Head::default();
    };
    let Some(head) = read_trimmed(&git_dir.join("HEAD")) else {
        return Head::default();
    };
    let Some(refname) = head.strip_prefix("ref:").map(str::trim) else {
        // Detached HEAD: the file holds the commit id.
        return Head {
            branch: None,
            sha: is_hex_sha(&head).then(|| short(&head)),
        };
    };
    let branch = refname
        .strip_prefix("refs/heads/")
        .unwrap_or(refname)
        .to_string();
    // Worktrees keep their refs in the main repository's git directory.
    let common = match read_trimmed(&git_dir.join("commondir")) {
        Some(c) if !c.is_empty() => {
            let p = Path::new(&c);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                git_dir.join(p)
            }
        }
        _ => git_dir.clone(),
    };
    let mut sha = None;
    for base in [&git_dir, &common] {
        if let Some(s) = read_trimmed(&base.join(refname))
            && is_hex_sha(&s)
        {
            sha = Some(short(&s));
            break;
        }
    }
    if sha.is_none()
        && let Ok(packed) = std::fs::read_to_string(common.join("packed-refs"))
    {
        sha = packed.lines().find_map(|line| {
            let (id, name) = line.split_once(' ')?;
            (name.trim() == refname && is_hex_sha(id)).then(|| short(id))
        });
    }
    Head {
        // `.invalid` is the placeholder git writes into HEAD for reftable repositories.
        branch: (!branch.ends_with(".invalid")).then_some(branch),
        sha,
    }
}

/// Branch and HEAD: from the files when possible, else one `git rev-parse` (reftable).
pub fn head(root: &Path, deadline: Instant) -> Head {
    let h = read_head(root);
    if h.sha.is_some() || !root.join(".git").exists() {
        return h;
    }
    // Unborn branch (no commit yet) also lands here; rev-parse then fails and we keep `h`.
    let Some(out) = run_git(
        root,
        &["rev-parse", "HEAD", "--abbrev-ref", "HEAD"],
        deadline,
    ) else {
        return h;
    };
    let text = String::from_utf8_lossy(&out);
    let mut lines = text.lines();
    let sha = lines
        .next()
        .filter(|s| is_hex_sha(s.trim()))
        .map(|s| short(s.trim()));
    let branch = lines
        .next()
        .map(str::trim)
        .filter(|b| !b.is_empty() && *b != "HEAD")
        .map(String::from);
    Head {
        branch: branch.or(h.branch),
        sha,
    }
}

/// Run `git -C <root> <args>` and return its stdout, or `None` when git is missing, fails
/// or does not finish before `deadline` (the child is killed then).
pub fn run_git(root: &Path, args: &[&str], deadline: Instant) -> Option<Vec<u8>> {
    if Instant::now() >= deadline {
        return None;
    }
    let mut child = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        // Never take the index lock: a hook must not get in the way of the user's git.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    // Read on a thread so a child that fills the pipe cannot dead-lock the wait below.
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(3));
            }
            Err(_) => break None,
        }
    };
    let out = reader.join().ok()?;
    match status {
        Some(s) if s.success() => Some(out),
        _ => None,
    }
}

/// Parse `git status --porcelain=v1 -z` output.
pub fn parse_status_z(out: &[u8]) -> Vec<GitStatusEntry> {
    let mut entries = Vec::new();
    let mut parts = out.split(|b| *b == 0);
    while let Some(part) = parts.next() {
        if part.len() < 4 {
            continue;
        }
        let xy = String::from_utf8_lossy(&part[..2]).to_string();
        let path = String::from_utf8_lossy(&part[3..]).to_string();
        // A rename or copy is followed by the original path as a separate field.
        if xy.contains('R') || xy.contains('C') {
            let _ = parts.next();
        }
        let status = if xy == "??" {
            "?".to_string()
        } else {
            xy.trim().to_string()
        };
        entries.push(GitStatusEntry { path, status });
        if entries.len() >= MAX_STATUS_ENTRIES {
            break;
        }
    }
    entries
}

/// Changed and untracked files of the working tree. `None` when git could not be asked.
pub fn status(root: &Path, deadline: Instant) -> Option<Vec<GitStatusEntry>> {
    run_git(
        root,
        &["status", "--porcelain=v1", "-z", "--untracked-files=normal"],
        deadline,
    )
    .map(|o| parse_status_z(&o))
}

/// Parse `git log --format=%H%x09%s` output.
pub fn parse_log(out: &[u8]) -> Vec<Commit> {
    String::from_utf8_lossy(out)
        .lines()
        .filter_map(|line| {
            let (sha, subject) = line.split_once('\t').unwrap_or((line, ""));
            is_hex_sha(sha.trim()).then(|| Commit {
                sha: short(sha.trim()),
                subject: subject.trim().to_string(),
            })
        })
        .take(MAX_COMMITS)
        .collect()
}

/// Commits made since `start_sha` (oldest first). Without a start commit nothing is
/// reported: we cannot tell which commits belong to the session.
pub fn commits_since(root: &Path, start_sha: Option<&str>, deadline: Instant) -> Vec<Commit> {
    let Some(start) =
        start_sha.filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit()))
    else {
        return Vec::new();
    };
    let range = format!("{start}..HEAD");
    let max = format!("--max-count={MAX_COMMITS}");
    let mut commits = run_git(root, &["log", "--format=%H%x09%s", &max, &range], deadline)
        .map(|o| parse_log(&o))
        .unwrap_or_default();
    commits.reverse();
    commits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        crate::outbox::testutil::scratch(&format!("git-{name}"))
    }

    #[test]
    fn reads_branch_and_sha_from_git_files() {
        let root = scratch("loose");
        let git = root.join(".git");
        std::fs::create_dir_all(git.join("refs/heads/feat")).unwrap();
        std::fs::write(git.join("HEAD"), "ref: refs/heads/feat/login\n").unwrap();
        let sha = "0123456789abcdef0123456789abcdef01234567";
        std::fs::write(git.join("refs/heads/feat/login"), format!("{sha}\n")).unwrap();
        let h = read_head(&root);
        assert_eq!(h.branch.as_deref(), Some("feat/login"));
        assert_eq!(h.sha.as_deref(), Some("0123456789"));
        assert_eq!(
            find_git_root(&root.join("a/b")).as_deref(),
            Some(root.as_path())
        );

        // Packed refs.
        std::fs::remove_file(git.join("refs/heads/feat/login")).unwrap();
        std::fs::write(
            git.join("packed-refs"),
            format!("# pack-refs with: peeled fully-peeled sorted\nffffffffffffffffffffffffffffffffffffffff refs/heads/main\n{sha} refs/heads/feat/login\n"),
        )
        .unwrap();
        assert_eq!(read_head(&root).sha.as_deref(), Some("0123456789"));

        // Detached HEAD.
        std::fs::write(git.join("HEAD"), format!("{sha}\n")).unwrap();
        let h = read_head(&root);
        assert_eq!(h.branch, None);
        assert_eq!(h.sha.as_deref(), Some("0123456789"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn no_git_directory_gives_empty_head() {
        let root = scratch("none");
        assert_eq!(read_head(&root), Head::default());
        // Unborn branch: a branch name but no commit.
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let h = read_head(&root);
        assert_eq!(h.branch.as_deref(), Some("main"));
        assert_eq!(h.sha, None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn worktree_git_file_is_followed() {
        let root = scratch("worktree");
        let main_git = root.join("main/.git");
        let wt_git = main_git.join("worktrees/wt");
        std::fs::create_dir_all(main_git.join("refs/heads")).unwrap();
        std::fs::create_dir_all(&wt_git).unwrap();
        let sha = "abcdefabcdefabcdefabcdefabcdefabcdefabcd";
        std::fs::write(main_git.join("refs/heads/topic"), sha).unwrap();
        std::fs::write(wt_git.join("HEAD"), "ref: refs/heads/topic\n").unwrap();
        std::fs::write(wt_git.join("commondir"), "../..\n").unwrap();
        let wt = root.join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", wt_git.display())).unwrap();
        let h = read_head(&wt);
        assert_eq!(h.branch.as_deref(), Some("topic"));
        assert_eq!(h.sha.as_deref(), Some("abcdefabcd"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn porcelain_status_is_parsed() {
        let out =
            b" M src/auth.rs\0?? tests/new file.rs\0R  src/new.rs\0src/old.rs\0A  docs/a.md\0";
        let entries = parse_status_z(out);
        let got: Vec<(&str, &str)> = entries
            .iter()
            .map(|e| (e.status.as_str(), e.path.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![
                ("M", "src/auth.rs"),
                ("?", "tests/new file.rs"),
                ("R", "src/new.rs"),
                ("A", "docs/a.md")
            ]
        );
        assert!(parse_status_z(b"").is_empty());
    }

    #[test]
    fn log_output_is_parsed() {
        let out = "0123456789abcdef0123456789abcdef01234567\tfeat: 로그인 잠금\nnot-a-sha\tx\nabcdefabcdefabcdefabcdefabcdefabcdefabcd\t\n";
        let commits = parse_log(out.as_bytes());
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].sha, "0123456789");
        assert_eq!(commits[0].subject, "feat: 로그인 잠금");
        assert_eq!(commits[1].subject, "");
    }

    #[test]
    fn missing_git_binary_degrades_silently() {
        // A deadline in the past must return immediately without starting anything.
        let past = Instant::now() - Duration::from_secs(1);
        assert!(run_git(Path::new("."), &["status"], past).is_none());
        assert!(
            commits_since(
                Path::new("."),
                None,
                Instant::now() + Duration::from_secs(1)
            )
            .is_empty()
        );
        assert!(
            commits_since(
                Path::new("."),
                Some("not hex"),
                Instant::now() + Duration::from_secs(1)
            )
            .is_empty()
        );
    }
}
