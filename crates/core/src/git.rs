//! Git/worktree operations and live state derivation.
//!
//! All git access goes through `git -C <dir>` so behavior doesn't depend on the
//! process working directory. Used to create per-issue worktrees and to derive
//! the at-a-glance git state shown in the overview (§3).

use std::path::{Path, PathBuf};
use std::process::Stdio;

use chrono::Utc;

use crate::model::{GitState, Worktree};
use crate::runner::{run_capture, shell, CommandOutput};
use crate::{Error, Result};

async fn git(dir: &Path, args: &str) -> Result<CommandOutput> {
    let cmd = format!("git -C \"{}\" {}", dir.display(), args);
    run_capture(&cmd, None).await
}

/// Create a worktree for an issue. With `create_branch`, passes `-b <branch>`. With `lock`,
/// git records that reason before it creates the folder, and keeps the worktree locked.
pub async fn add_worktree(
    repo_dir: &Path,
    worktree_path: &Path,
    branch: Option<&str>,
    create_branch: bool,
    base: Option<&str>,
    lock: Option<&str>,
) -> Result<Worktree> {
    let mut args = String::from("worktree add");
    if let Some(reason) = lock {
        args.push_str(&format!(" --lock --reason \"{reason}\""));
    }
    if create_branch {
        if let Some(b) = branch {
            args.push_str(&format!(" -b {b}"));
        }
    }
    args.push_str(&format!(" \"{}\"", worktree_path.display()));
    if let Some(base) = base {
        args.push_str(&format!(" {base}"));
    }
    let out = git(repo_dir, &args).await?;
    if !out.success() {
        return Err(Error::command(format!(
            "git worktree add failed: {}",
            out.stderr.trim()
        )));
    }
    Ok(Worktree {
        path: worktree_path.display().to_string(),
        issue_key: None,
        branch: branch.map(|s| s.to_string()),
        created_at: Utc::now(),
    })
}

/// Parse `git worktree list --porcelain` into (path, branch) pairs.
pub async fn list_worktrees(repo_dir: &Path) -> Result<Vec<(String, Option<String>)>> {
    let out = git(repo_dir, "worktree list --porcelain").await?;
    if !out.success() {
        return Err(Error::command(format!(
            "git worktree list failed: {}",
            out.stderr.trim()
        )));
    }
    let mut result = Vec::new();
    let mut cur_path: Option<String> = None;
    let mut cur_branch: Option<String> = None;
    for line in out.stdout.lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
            // flush previous
            if let Some(path) = cur_path.take() {
                result.push((path, cur_branch.take()));
            }
            cur_path = Some(p.trim().to_string());
        } else if let Some(b) = line.strip_prefix("branch ") {
            cur_branch = Some(b.trim().trim_start_matches("refs/heads/").to_string());
        }
    }
    if let Some(path) = cur_path.take() {
        result.push((path, cur_branch.take()));
    }
    Ok(result)
}

/// A missing worktree is an error. For an existing worktree, missing pieces
/// (e.g. no upstream) are reported as zero/none.
pub async fn git_state(path: &Path) -> Result<GitState> {
    tokio::fs::metadata(path).await?;
    let mut st = GitState::default();

    if let Ok(o) = git(path, "rev-parse --abbrev-ref HEAD").await {
        if o.success() {
            let b = o.stdout.trim();
            if !b.is_empty() {
                st.branch = Some(b.to_string());
            }
        }
    }

    if let Ok(o) = git(path, "status --porcelain").await {
        st.dirty = o.success() && !o.stdout.trim().is_empty();
    }

    // left-right count vs upstream: "<behind>\t<ahead>". Fails with no upstream.
    if let Ok(o) = git(path, "rev-list --left-right --count @{upstream}...HEAD").await {
        if o.success() {
            let parts: Vec<&str> = o.stdout.split_whitespace().collect();
            if parts.len() == 2 {
                st.behind = parts[0].parse().unwrap_or(0);
                st.ahead = parts[1].parse().unwrap_or(0);
            }
        }
    }

    if let Ok(o) = git(path, "log -1 --pretty=%s").await {
        if o.success() {
            let s = o.stdout.trim();
            if !s.is_empty() {
                st.last_commit_summary = Some(s.to_string());
            }
        }
    }

    Ok(st)
}

/// Run git and return trimmed stdout, or its stderr as the error.
async fn git_ok(dir: &Path, args: &str) -> Result<String> {
    let out = git(dir, args).await?;
    if !out.success() {
        let verb = args.split(' ').next().unwrap_or_default();
        return Err(Error::command(format!("git {verb}: {}", out.stderr.trim())));
    }
    Ok(out.stdout.trim().to_owned())
}

/// The file in a worktree's own Git data that says which run it was made for. Git keeps it
/// when the worktree moves and deletes it with the worktree.
const MARK: &str = "clabby-run";

/// The path of a file in a worktree's own Git data.
async fn own_file(worktree: &Path, name: &str) -> Result<PathBuf> {
    let file = git_ok(worktree, &format!("rev-parse --git-path {name}")).await?;
    Ok(worktree.join(file))
}

pub async fn mark(worktree: &Path, run: &str) -> Result<()> {
    Ok(std::fs::write(own_file(worktree, MARK).await?, run)?)
}

/// The run that a worktree was marked with, if any.
pub async fn marked(worktree: &Path) -> Result<Option<String>> {
    read_own(worktree, MARK).await
}

/// The reason a worktree is locked with, if any.
pub async fn lock_reason(worktree: &Path) -> Result<Option<String>> {
    read_own(worktree, "locked").await
}

pub async fn unlock(worktree: &Path) -> Result<()> {
    let args = format!("worktree unlock \"{}\"", worktree.display());
    git_ok(worktree, &args).await.map(|_| ())
}

async fn read_own(worktree: &Path, name: &str) -> Result<Option<String>> {
    match std::fs::read_to_string(own_file(worktree, name).await?) {
        // The mark is empty if Clabby stopped while writing it.
        Ok(text) => Ok(Some(text.trim().to_owned()).filter(|text| !text.is_empty())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// The commit checked out in a worktree.
pub async fn head(worktree: &Path) -> Result<String> {
    git_ok(worktree, "rev-parse --verify HEAD").await
}

/// Whether the checked-out commit is on a remote branch, as last fetched or pushed.
pub async fn is_on_remote(worktree: &Path) -> Result<bool> {
    let branches = git_ok(worktree, "branch -r --contains HEAD").await?;
    Ok(!branches.is_empty())
}

/// Files that would be lost with a worktree: every change, untracked file and
/// ignored path, except ignored paths named by `disposable`.
pub async fn files_at_risk(worktree: &Path, disposable: &[String]) -> Result<Vec<String>> {
    let args = "status --porcelain --untracked-files=normal --ignored=traditional";
    let out = git(worktree, args).await?;
    if !out.success() {
        return Err(Error::command(format!("git status: {}", out.stderr.trim())));
    }
    let may_delete = |path: &str| {
        let path = path.trim_end_matches('/');
        disposable.iter().any(|d| {
            let d = d.trim_end_matches('/');
            path == d || path.ends_with(&format!("/{d}"))
        })
    };
    let at_risk = |line: &&str| !line.strip_prefix("!! ").is_some_and(may_delete);
    let shown = out.stdout.lines().filter(at_risk);
    let mut files: Vec<_> = shown
        .map(|line| line.get(3..).unwrap_or(line).to_owned())
        .collect();
    for file in hidden_changes(worktree).await? {
        if !files.contains(&file) {
            files.push(format!("{file} (hidden from git status)"));
        }
    }
    Ok(files)
}

/// Changed files that `git status` leaves out, because someone marked them with
/// `git update-index --skip-worktree` or `--assume-unchanged`. Leaves the marks alone.
async fn hidden_changes(worktree: &Path) -> Result<Vec<String>> {
    // S or a small letter before the name is such a mark.
    let tracked = git_ok(worktree, "ls-files -v").await?;
    let marked = |line: &str| line.starts_with(|c: char| c == 'S' || c.is_ascii_lowercase());
    if !tracked.lines().any(marked) {
        return Ok(Vec::new());
    }
    // Compare with a second index, which has no marks.
    let index = git_ok(worktree, "rev-parse --git-path index").await?;
    let index = worktree.join(index).with_file_name("index.clabby");
    // Left by a crash. Nothing else uses it, because releases run one at a time.
    let _ = std::fs::remove_file(index.with_file_name("index.clabby.lock"));
    let ask = |args: &str| {
        let args = format!(
            "-C \"{}\" -c core.sparseCheckout=false {args}",
            worktree.display()
        );
        let mut command = shell(&format!("git {args}"));
        command.env("GIT_INDEX_FILE", &index).stdin(Stdio::null());
        async move { std::io::Result::Ok(CommandOutput::from(command.output().await?)) }
    };
    let mut out = ask("read-tree HEAD").await?;
    if out.success() {
        out = ask("status --porcelain --untracked-files=no").await?;
    }
    let _ = std::fs::remove_file(&index);
    if !out.success() {
        return Err(Error::command(format!("git status: {}", out.stderr.trim())));
    }
    // A missing file has no changes to lose, and a sparse checkout leaves files out.
    let changed = out.stdout.lines().filter(|line| !line.starts_with(" D"));
    Ok(changed
        .filter_map(|line| line.get(3..))
        .map(str::to_owned)
        .collect())
}

/// Whether a local branch with exactly this name exists.
pub async fn branch_exists(repo_dir: &Path, name: &str) -> Result<bool> {
    let args = format!("show-ref --verify --quiet \"refs/heads/{name}\"");
    let out = git(repo_dir, &args).await?;
    match out.status {
        0 => Ok(true),
        1 => Ok(false),
        _ => Err(Error::command(format!(
            "git show-ref: {}",
            out.stderr.trim()
        ))),
    }
}

/// Rename a worktree's folder. Git refuses, and changes nothing, if the worktree is
/// locked, has submodules or, on Windows, is in use.
pub async fn move_worktree(repo_dir: &Path, from: &Path, to: &Path) -> Result<()> {
    let args = format!("worktree move \"{}\" \"{}\"", from.display(), to.display());
    git_ok(repo_dir, &args).await.map(|_| ())
}

/// Whether git has a worktree registered at `path`, even if its folder is gone.
pub async fn is_listed(repo_dir: &Path, path: &Path) -> Result<bool> {
    // The folder may not exist, so resolve its parent instead.
    let resolve = |p: &Path| -> Option<PathBuf> {
        let parent = p.parent()?.canonicalize().ok()?;
        Some(parent.join(p.file_name()?))
    };
    let wanted = resolve(path);
    let known = list_worktrees(repo_dir).await?;
    Ok(known.iter().any(|(known, _)| {
        let known = Path::new(known);
        match &wanted {
            Some(wanted) => resolve(known).as_ref() == Some(wanted),
            // Its drive may be missing. The same name is reason enough to be careful.
            None => known.file_name() == path.file_name(),
        }
    }))
}

/// Clear the registration of a worktree whose folder is gone. Never deletes files: git
/// would follow directory junctions out of the worktree.
pub async fn forget_worktree(repo_dir: &Path, path: &Path) -> Result<()> {
    if path.exists() {
        return Err(Error::other(format!("{} still exists", path.display())));
    }
    let args = format!("worktree remove \"{}\"", path.display());
    git_ok(repo_dir, &args).await.map(|_| ())
}
