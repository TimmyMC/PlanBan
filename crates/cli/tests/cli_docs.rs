//! Living documentation (Constitution §9).
//!
//! trycmd executes the markdown transcripts under `docs/cli/*.md` as black-box
//! snapshot tests against the compiled `clabby` binary. The docs ARE the test: if
//! output drifts, the build fails. After an intentional CLI change, regenerate the
//! snapshots with:
//!
//!   TRYCMD=overwrite cargo test -p clabby --test cli_docs
//!
//! Requires `node` and `git` on PATH (the offline fake tracker is a node script).

const DOCS: &str = "../../docs/cli";

#[test]
fn cli_docs() {
    // trycmd only warns when it has nothing to run.
    let has_transcripts = std::fs::read_dir(DOCS)
        .expect("read docs/cli")
        .map(|entry| entry.expect("list docs/cli").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "md"))
        .any(|path| {
            let text = std::fs::read_to_string(path).expect("read a transcript");
            text.contains("```console\n$ ")
        });
    assert!(has_transcripts, "no transcripts found in docs/cli/*.md");

    trycmd::TestCases::new().case(format!("{DOCS}/*.md"));
}
