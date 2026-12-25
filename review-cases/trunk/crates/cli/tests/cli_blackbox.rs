use crate::common::sample_project;

#[test]
fn sync_summary() {
    let project = sample_project();
    project.run("sync").assert().success()
        .stdout("Synced 2 issues\n");
}
