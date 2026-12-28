"""Runs the real scripts/gate-guard.sh on small changes in a temporary repository."""
import os
import shutil
import subprocess
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parent.parent
BASH = shutil.which("bash")  # On Windows, plain "bash" could start WSL.
SESSIONS = "crates/cli/tests/random_sessions.rs"
WORKFLOW = ".github/workflows/ci.yml"
TEST = "#[test]\nfn adds() {\n    assert_eq!(1 + 1, 2);\n}\n"
BASE = {
    "src/lib.rs": TEST,
    # Without assertions, so that deleting them breaks one rule only.
    "crates/core/tests/e2e.rs": "// tests\n",
    "ui/src/empty.test.tsx": "// tests\n",
    "ui/tests/board.spec.ts": "// tests\n",
    "crates/core/tests/architecture.rs": TEST,
    "crates/cli/tests/cli_docs.rs": TEST,
    "crates/cli/tests/use_case_coverage.rs": TEST,
    "ui/src/use-case-coverage.test.ts": 'it("covers", () => {});\n',
    "ui/src/board.test.tsx": 'it("shows", () => {\n  expect(1).toBe(1);\n});\n',
    "ui/vite.config.ts": "export default { thresholds: { lines: 90 } };\n",
    "docs/cli/status.md": "$ clabby status\n",
    "docs/use-cases.md": "| Status | `cli_blackbox::status` |\n| Move | `flow/move` |\n",
    "scripts/gate-guard.sh": "# the guard\n",
    "scripts/ci.sh": "cargo fmt --check\ncargo clippy -- -D warnings\npnpm install --frozen-lockfile\n",
    "Cargo.toml": '[dependencies]\nserde = "1.0.0"\n',
    WORKFLOW: "steps:\n  - uses: actions/checkout@v6\n",
    ".github/test_gate_guard.py": "# the tests\n",
    # The real ones, so that a rename that blinds the guard fails here.
    **{path: (ROOT / path).read_text(encoding="utf-8")
       for path in (SESSIONS, ".cargo/mutants.toml", ".config/nextest.toml", ".github/coverage-thresholds.json")},
}


class GateGuard(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        folder = TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        cls.repo = Path(folder.name) / "repo"
        cls.repo.mkdir()
        cls.flagged = Path(folder.name) / "flagged"
        cls.git("init", "-q", "-b", "trunk")
        cls.commit(BASE)

    @classmethod
    def git(cls, *args):
        settings = ("user.name=t", "user.email=t@example.com", "commit.gpgsign=false", "core.autocrlf=false",
                    "core.hooksPath=none")
        subprocess.run(["git", *(part for s in settings for part in ("-c", s)), *args], cwd=cls.repo, check=True)

    @classmethod
    def commit(cls, files):
        for path, text in files.items():
            file = cls.repo / path
            if text is None:
                file.unlink()
            else:
                file.parent.mkdir(parents=True, exist_ok=True)
                file.write_text(text, encoding="utf-8", errors="surrogateescape", newline="\n")
        cls.git("add", "-A")
        cls.git("commit", "-q", "-m", "change")

    def guard(self, files, **env):
        """The exit code, the findings and the flagged files for a branch that writes `files`."""
        self.git("checkout", "-q", "-B", "change", "trunk")
        self.commit(files)
        self.flagged.unlink(missing_ok=True)
        # CI sets these for the PR that runs this test.
        clean = {**os.environ, "GITHUB_ACTOR": "", "GATE_CHANGE_APPROVED": ""}
        run = subprocess.run([BASH, (ROOT / "scripts/gate-guard.sh").as_posix(), "trunk"], cwd=self.repo,
                             env={**clean, "GATE_GUARD_FILES_OUT": self.flagged.as_posix(), **env},
                             capture_output=True, text=True, encoding="utf-8")
        flagged = self.flagged.read_text(encoding="utf-8").split() if self.flagged.exists() else []
        return run.returncode, [line[4:] for line in run.stdout.splitlines() if line.startswith("  - ")], flagged

    def catches(self, finding, path, text, **env):
        with self.subTest(path=path, text=text and text[-80:]):
            code, findings, flagged = self.guard({path: text}, **env)
            self.assertEqual((code, len(findings), flagged), (1, 1, [path]), findings)
            self.assertIn(finding, findings[0])

    def passes(self, files, **env):
        with self.subTest(files=list(files), text=str(list(files.values()))[-80:]):
            self.assertEqual(self.guard(files, **env), (0, [], []))

    def edit(self, path, old, new):
        self.assertIn(old, BASE[path])
        return BASE[path].replace(old, new, 1)

    def test_a_deleted_test_file(self):
        for path in ("docs/cli/status.md", "ui/src/empty.test.tsx", "ui/tests/board.spec.ts", "crates/core/tests/e2e.rs"):
            self.catches("deleted test file", path, None)

    def test_fewer_tests_or_assertions(self):
        self.catches("net removal", "src/lib.rs", self.edit("src/lib.rs", "    assert_eq!(1 + 1, 2);\n", ""))
        self.catches("net removal", "src/lib.rs", self.edit("src/lib.rs", "#[test]\n", ""))
        path = "ui/src/board.test.tsx"
        self.catches("net removal", path, self.edit(path, "  expect(1).toBe(1);\n", ""))

    def test_every_form_of_ignore(self):
        for ignore in ("#[ignore]", '#[ignore = "flaky"]', '#[ignore="flaky"]', "#[ ignore ]", "#[test] #[ignore]",
                       "#[ignore] // flaky", "#[cfg_attr(windows, ignore)]", '#[cfg_attr(windows, ignore = "flaky")]',
                       '#[cfg_attr(all(unix, feature = "x"), allow(dead_code), ignore)]',
                       '#[cfg_attr(\n    windows,\n    ignore = "flaky"\n)]', "#[cfg_attr(\n    windows,\n    ignore\n)]",
                       '#[doc = "http://x"] #[ignore]', "#[/**/ignore]", "#[cfg_attr(windows, /* x */ ignore)]"):
            self.catches("skip/disable", "src/lib.rs", f"{ignore}\n{TEST}")

    def test_other_ways_to_skip_a_test(self):
        path = "ui/src/board.test.tsx"
        for skip in ("it.skip(", "test.skip(", "describe.skip(", "it.only("):
            self.catches("skip/disable", path, BASE[path] + f'{skip}"x", () => {{}});\n')
        for line in ("continue-on-error: true", "if: false"):
            self.catches("skip/disable", "action.yml", f"{line}\n")
        self.catches("skip/disable", "test.py", "@pytest.mark.xfail\n")

    def test_a_changed_threshold(self):
        self.catches("threshold", "ui/vite.config.ts", self.edit("ui/vite.config.ts", "90", "80"))
        for line in ("cargo llvm-cov --fail-under-lines 10", "pytest --fail-under 10", "fail_under = 10",
                     "coverageThreshold: {}"):
            self.catches("threshold", "coverage.txt", f"{line}\n")

    def test_large_and_binary_changes_hide_nothing(self):
        lower = self.edit("ui/vite.config.ts", "90", "80")
        skip = "#[ignore]\n" + TEST
        for path, text, other in (("ui/vite.config.ts", lower, {"zzz.txt": "a long line of text\n" * 20000}),
                                  ("src/lib.rs", skip, {".gitattributes": "*.rs -diff\n"}),
                                  ("src/lib.rs", "// \0\n" + skip, {}),
                                  ("src/lib.rs", skip, {"a.txt": "\udcff ignore\n"})):
            with self.subTest(path=path, other=list(other)):
                code, findings, flagged = self.guard({path: text, **other})
                self.assertEqual((code, len(findings), flagged), (1, 1, [path]), findings)

    def test_a_removed_strictness_flag(self):
        for flag in (" --check", " -- -D warnings", " --frozen-lockfile"):
            self.catches("strictness flag", "scripts/ci.sh", self.edit("scripts/ci.sh", flag, ""))

    def test_any_change_to_the_gate_machinery(self):
        for path in ("crates/cli/tests/use_case_coverage.rs", "ui/src/use-case-coverage.test.ts",
                     "crates/core/tests/architecture.rs", "crates/cli/tests/cli_docs.rs", "scripts/gate-guard.sh",
                     ".github/test_gate_guard.py", ".cargo/mutants.toml", ".config/nextest.toml",
                     ".github/coverage-thresholds.json", WORKFLOW):
            self.catches("gate/CI machinery", path, BASE[path] + "\n")
        for path in (".cargo/mutants.toml", ".config/nextest.toml", ".github/coverage-thresholds.json"):
            with self.subTest(moved=path):
                self.assertEqual(self.guard({path: None, "moved": BASE[path]})[2], [path])

    def test_a_changed_number_or_length_of_fixed_sessions(self):
        first = '    "start 1, open 1, close 1, release 1, free 1, create 1, cleanup 1",\n'
        for old, new in (("const LENGTH: usize = 16;", "const LENGTH: usize = 2;"),
                         ("let mut left = LENGTH;", "let mut left = LENGTH / 8;"),
                         ("WRITTEN.len() as u64 + 1", "WRITTEN.len() as u64"),
                         (first, first.replace("open 1, close 1, ", "")), ("const WRITTEN", "const RENAMED")):
            self.catches("fixed random sessions", SESSIONS, self.edit(SESSIONS, old, new))
        fewer = self.edit(SESSIONS, first, "").replace("const WRITTEN: [&str; 4]", "const WRITTEN: [&str; 3]")
        self.catches("fixed random sessions", SESSIONS, fewer)

    def test_a_removed_use_case(self):
        for row in BASE["docs/use-cases.md"].splitlines(keepends=True):
            self.catches("use-case registry", "docs/use-cases.md", self.edit("docs/use-cases.md", row, ""))

    def test_harmless_changes_pass(self):
        self.passes({"src/lib.rs": TEST + TEST.replace("adds", "adds_again"), "crates/core/tests/new.rs": TEST})
        self.passes({"src/lib.rs": self.edit("src/lib.rs", "1 + 1, 2", "2 + 2, 4")})
        self.passes({"docs/use-cases.md": BASE["docs/use-cases.md"] + "| Sync | `cli_blackbox::sync` |\n"})
        self.passes({"src/lib.rs": TEST + "// If it is missing, ignore\n// the error.\nfn ignore() { ignored(1) }\n"
                                          'const STEPS: &str = "hide, ignore, build";\n',
                     "README.md": "Never add `#[ignore]`.\n"})
        for old, new in (("const SHORTEN_FOR", "/// Not LENGTH, WRITTEN.\nconst SHORTEN_FOR"),
                         ("fn random(", "fn new_step() {}\n\nfn random("),
                         ("release 1 killed after 5, release 1 failed", "release 1 killed after 6, release 1 failed")):
            self.passes({SESSIONS: self.edit(SESSIONS, old, new)})

    def test_dependabot_can_bump_versions(self):
        dependabot = {"GITHUB_ACTOR": "dependabot[bot]"}
        self.passes({WORKFLOW: self.edit(WORKFLOW, "@v6", "@v7")}, **dependabot)
        self.passes({"Cargo.toml": self.edit("Cargo.toml", "1.0.0", "1.0.1")}, **dependabot)
        self.catches("gate/CI machinery", ".cargo/mutants.toml", "\n", **dependabot)

    def test_the_owner_can_approve(self):
        code, findings, flagged = self.guard({"scripts/gate-guard.sh": "\n"}, GATE_CHANGE_APPROVED="true")
        self.assertEqual((code, len(findings), flagged), (0, 1, ["scripts/gate-guard.sh"]))
