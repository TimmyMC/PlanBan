use clabby_core::config::Config;
use clabby_core::db::Db;
use clabby_core::events::{Event, EventBus};
use clabby_core::model::SessionStatus;
use clabby_core::session::run_managed;
use serde_json::json;

fn config(cmd: &str) -> Config {
    serde_json::from_value(json!({
        "project": {"name": "test"},
        "tracker": {
            "fetch": "",
            "map": {"items": "issues", "key": "key", "summary": "summary", "status": "status"}
        },
        "agents": {"test": {"cmd": cmd}}
    }))
    .unwrap()
}

#[tokio::test]
async fn nonzero_exit_returns_and_persists_failed_session() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Db::connect(tmp.path().join("clabby.db")).await.unwrap();
    let session = run_managed(&db, &EventBus::new(), &config("exit 1"), "PROJ-1", "test")
        .await
        .unwrap();

    assert_eq!(session.status, SessionStatus::Failed);
    assert_eq!(session.exit_code, Some(1));
    let stored = db.get_session(session.id).await.unwrap().unwrap();
    assert_eq!(stored.status, session.status);
    assert_eq!(stored.exit_code, session.exit_code);
}

#[tokio::test]
async fn managed_session_publishes_stdout_between_running_and_exited() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Db::connect(tmp.path().join("clabby.db")).await.unwrap();
    let bus = EventBus::new();
    let mut events = bus.subscribe();
    let session = run_managed(&db, &bus, &config("echo hello"), "PROJ-1", "test")
        .await
        .unwrap();

    let assert_status = |event: Event, expected: &str| match event {
        Event::SessionStatus {
            session_id,
            issue_key,
            status,
        } => {
            assert_eq!(session_id, session.id);
            assert_eq!(issue_key, "PROJ-1");
            assert_eq!(status, expected);
        }
        other => panic!("expected {expected} status, got {other:?}"),
    };

    assert_status(events.try_recv().unwrap(), "running");
    match events.try_recv().unwrap() {
        Event::SessionLog {
            session_id,
            stream,
            line,
            ..
        } => {
            assert_eq!(session_id, session.id);
            assert_eq!(stream, "stdout");
            assert_eq!(line, "hello");
        }
        other => panic!("expected stdout log, got {other:?}"),
    }
    assert_status(events.try_recv().unwrap(), "exited");
}
