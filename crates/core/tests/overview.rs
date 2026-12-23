use std::path::Path;
use std::process::Command;

use chrono::Utc;
use clabby_core::db::{Db, NewSession};
use clabby_core::model::{Issue, SessionKind, SessionStatus, Worktree};
use clabby_core::overview;

async fn setup(keys: &[&str]) -> (tempfile::TempDir, Db) {
    let tmp = tempfile::tempdir().unwrap();
    let db = Db::connect(tmp.path().join("clabby.db")).await.unwrap();
    for &key in keys {
        db.upsert_issue(&Issue::new(key, "Test issue", "todo"))
            .await
            .unwrap();
    }
    (tmp, db)
}

async fn record_worktree(db: &Db, path: &Path) {
    db.upsert_worktree(&Worktree {
        path: path.to_str().unwrap().into(),
        issue_key: Some("K-1".into()),
        branch: None,
        created_at: Utc::now(),
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn empty_list() {
    let (_tmp, db) = setup(&[]).await;
    assert!(overview::build(&db).await.unwrap().is_empty());
}

#[tokio::test]
async fn no_worktree() {
    let (_tmp, db) = setup(&["K-1"]).await;
    let rows = overview::build(&db).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].issue.key, "K-1");
    assert!(rows[0].worktree_path.is_none());
    assert!(rows[0].git.is_none());
    assert!(rows[0].sessions.is_empty());
}

#[tokio::test]
async fn session_association() {
    let (_tmp, db) = setup(&["K-1", "K-2"]).await;
    let mut expected = Vec::new();
    for _ in 0..2 {
        let session = db
            .insert_session(NewSession {
                issue_key: "K-1",
                kind: SessionKind::Managed,
                pid: None,
                worktree_path: None,
                branch: None,
                agent: None,
                status: SessionStatus::Running,
                log_path: None,
            })
            .await
            .unwrap();
        expected.push(session.id);
    }

    let rows = overview::build(&db).await.unwrap();
    assert_eq!(rows.len(), 2);
    let first = rows.iter().find(|r| r.issue.key == "K-1").unwrap();
    let second = rows.iter().find(|r| r.issue.key == "K-2").unwrap();
    let mut ids: Vec<_> = first.sessions.iter().map(|s| s.id).collect();
    ids.sort_unstable();
    assert_eq!(ids, expected);
    assert!(second.sessions.is_empty());
}

#[tokio::test]
async fn git_state_degradation() {
    let (tmp, db) = setup(&["K-1"]).await;
    let missing = tmp.path().join("missing");
    record_worktree(&db, &missing).await;

    assert!(clabby_core::git::git_state(&missing).await.is_err());
    let rows = overview::build(&db).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].worktree_path.as_deref(), missing.to_str());
    assert!(rows[0].git.is_none(), "got {:?}", rows[0].git);
}

#[tokio::test]
async fn git_state_happy_path() {
    let (tmp, db) = setup(&["K-1"]).await;
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    for args in [
        &["init", "-b", "overview-test"][..],
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "--no-gpg-sign",
            "--allow-empty",
            "-m",
            "seed",
        ],
    ] {
        let output = Command::new("git")
            .current_dir(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
    record_worktree(&db, &repo).await;

    let rows = overview::build(&db).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].worktree_path.as_deref(), repo.to_str());
    let git = rows[0].git.as_ref().unwrap();
    assert_eq!(git.branch.as_deref(), Some("overview-test"));
    assert_eq!((git.ahead, git.behind), (0, 0));
}
