use std::{path::Path, process::Command};

use gitoui::git::{self, Ref, RefScope, SortCommit};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// main with two commits, a tag, and `origin/feature` one commit ahead
/// that no local branch reaches.
fn sample_repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-q", "-b", "main"]);
    git(repo, &["commit", "-q", "--allow-empty", "-m", "A"]);
    git(repo, &["commit", "-q", "--allow-empty", "-m", "B"]);
    git(repo, &["tag", "v1", "HEAD~1"]);
    git(repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let tree = git(repo, &["rev-parse", "HEAD^{tree}"]);
    let f = git(repo, &["commit-tree", &tree, "-p", "HEAD", "-m", "F"]);
    git(repo, &["update-ref", "refs/remotes/origin/feature", &f]);
    dir
}

fn messages(repo: &git::Repository) -> Vec<String> {
    repo.all_commits()
        .iter()
        .map(|c| c.commit_message.clone())
        .collect()
}

#[test]
fn all_branches_lists_the_remote_ones() {
    let dir = sample_repo();
    let repo =
        git::Repository::load(dir.path(), SortCommit::Chronological, None, RefScope::All).unwrap();
    assert!(messages(&repo).contains(&"F".to_string()));
    assert!(repo
        .all_refs()
        .iter()
        .any(|r| matches!(r, Ref::RemoteBranch { .. })));
}

#[test]
fn local_only_hides_remote_branches_and_what_only_they_reach() {
    let dir = sample_repo();
    let repo = git::Repository::load(
        dir.path(),
        SortCommit::Chronological,
        None,
        RefScope::LocalOnly,
    )
    .unwrap();
    assert_eq!(messages(&repo), ["B", "A"]);
    let refs = repo.all_refs();
    assert!(!refs.iter().any(|r| matches!(r, Ref::RemoteBranch { .. })));
    assert!(refs.iter().any(|r| r.name() == "main"));
    assert!(refs.iter().any(|r| r.name() == "v1"));
}
