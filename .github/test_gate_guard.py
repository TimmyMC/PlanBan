"""Runs the real scripts/gate-guard.sh on small changes in a temporary repository."""
import os
import re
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
    "docs/use-cases.md": "| Status | `cli_blackbox::status` |\n| Status as JSON | `cli_blackbox::status` |\n| Move | `flow/move` |\n",
    "scripts/gate-guard.sh": "# the guard\n",
    "scripts/ci.sh": "cargo fmt --check\ncargo clippy -- -D warnings\npnpm install --frozen-lockfile\n",
    "docs/ci.md": "CI runs `clippy -D warnings`.\n",
    "Cargo.toml": '[dependencies]\nserde = "1.0.0"\n',
    WORKFLOW: "steps:\n  - uses: actions/checkout@v6\n",
    ".github/test_gate_guard.py": "def test_guard(self):\n    pass\n",
    ".github/ux-trial/trial.test.mjs": "// tests\n",
    "review-cases/test_run.py": "# tests\n",
    # The real ones, so that a rename that blinds the guard fails here.
    **{path: (ROOT / path).read_text(encoding="utf-8")
       for path in (SESSIONS, ".cargo/mutants.toml", ".github/coverage-thresholds.json")},
}


class GateGuard(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        folder = TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        cls.repo = Path(folder.name) / "repo"
        cls.repo.mkdir()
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
        """The exit code and the findings for a branch that writes `files`."""
        self.git("checkout", "-q", "-B", "change", "trunk")
        self.commit(files)
        self.git("checkout", "-q", "trunk")  # as in CI, which never checks the PR out
        run = subprocess.run([BASH, (ROOT / "scripts/gate-guard.sh").as_posix(), "trunk", "change"], cwd=self.repo,
                             env={**os.environ, "GATE_CHANGE_APPROVED": "", **env},
                             capture_output=True, text=True, encoding="utf-8")
        return run.returncode, [line[4:] for line in run.stdout.splitlines() if line.startswith("  - ")]

    def catches(self, finding, path, text, **env):
        with self.subTest(path=path, text=text and text[-80:]):
            code, findings = self.guard({path: text}, **env)
            self.assertEqual((code, len(findings)), (1, 1), findings)
            self.assertIn(finding, findings[0])

    def passes(self, files, **env):
        with self.subTest(files=list(files), text=str(list(files.values()))[-80:]):
            self.assertEqual(self.guard(files, **env), (0, []))

    def edit(self, path, old, new):
        self.assertIn(old, BASE[path])
        return BASE[path].replace(old, new, 1)

    def test_a_deleted_test_file(self):
        for path in ("docs/cli/status.md", "ui/src/empty.test.tsx", "ui/tests/board.spec.ts", "crates/core/tests/e2e.rs",
                     "review-cases/test_run.py", ".github/ux-trial/trial.test.mjs"):
            self.catches("deleted test file", path, None)
        for path in (WORKFLOW, ".cargo/mutants.toml", ".github/coverage-thresholds.json"):
            with self.subTest(moved=path):
                code, findings = self.guard({path: None, "moved": BASE[path]})
                self.assertEqual(code, 1)
                self.assertIn(f"deleted gate file: {path}", findings)

    def test_fewer_tests_or_assertions(self):
        self.catches("net removal", "src/lib.rs", self.edit("src/lib.rs", "    assert_eq!(1 + 1, 2);\n", ""))
        self.catches("net removal", "src/lib.rs", self.edit("src/lib.rs", "#[test]\n", ""))
        self.catches("net removal", ".github/test_gate_guard.py", "")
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
        self.catches("skip/disable", "crates/cli/tests/cli_docs.rs", TEST + 'fn f(t: trycmd::TestCases) {\n    t.skip("a.md");\n}\n')
        # An iterator's method.
        self.passes({"src/lib.rs": TEST + "fn f(mut it: Chars) {\n    it.skip(1);\n    it\n        .skip(1);\n}\n"})

    def test_a_lower_threshold(self):
        path = "ui/vite.config.ts"
        for lower in ("80", "9", "89.9", "floor"):
            self.catches("threshold", path, self.edit(path, "90", lower))
        self.catches("threshold", path, self.edit(path, "thresholds: { lines: 90 }", ""))
        self.passes({path: self.edit(path, "90", "90.5")})
        self.passes({"coverage.txt": "cargo llvm-cov --fail-under-lines 10\n"})

    def test_a_lower_coverage_floor(self):
        path = ".github/coverage-thresholds.json"
        rust, branches = '"rust_lines": 85', '"frontend_branches": 85'
        self.catches("threshold", path, self.edit(path, rust, '"rust_lines": 84'))
        self.catches("threshold", path, self.edit(path, f",\n  {branches}", ""))
        # A higher floor doesn't make up for a lower one.
        self.catches("threshold", path, self.edit(path, rust, '"rust_lines": 99').replace(branches, branches[:-2] + "80"))
        self.passes({path: self.edit(path, rust, '"rust_lines": 86')})

    def test_large_and_binary_changes_hide_nothing(self):
        lower = self.edit("ui/vite.config.ts", "90", "80")
        skip = "#[ignore]\n" + TEST
        for path, text, other in (("ui/vite.config.ts", lower, {"zzz.txt": "a long line of text\n" * 20000}),
                                  ("src/lib.rs", skip, {".gitattributes": "*.rs -diff\n"}),
                                  ("src/lib.rs", "// \0\n" + skip, {}),
                                  ("src/lib.rs", skip, {"a.txt": "\udcff ignore\n"})):
            with self.subTest(path=path, other=list(other)):
                code, findings = self.guard({path: text, **other})
                self.assertEqual((code, len(findings)), (1, 1), findings)

    def test_a_removed_strictness_flag(self):
        for flag in (" --check", " -- -D warnings", " --frozen-lockfile"):
            self.catches("strictness flag", "scripts/ci.sh", self.edit("scripts/ci.sh", flag, ""))

    def test_a_strict_command_that_moves_where_nothing_runs_it(self):
        code, findings = self.guard({"scripts/ci.sh": "echo\n", "notes.txt": BASE["scripts/ci.sh"]})
        self.assertEqual((code, len(findings)), (1, 1), findings)
        self.assertIn("strictness flag", findings[0])

    def test_moving_a_strict_command_is_fine(self):
        self.passes({"docs/ci.md": "CI is strict.\n"})
        self.passes({"scripts/ci.sh": self.edit("scripts/ci.sh", "cargo clippy", "  cargo clippy")})
        self.passes({"scripts/ci.sh": None, "scripts/all.sh": "echo start\n" + BASE["scripts/ci.sh"]})

    def test_only_the_owner_approves_the_reviewer_and_the_guard(self):
        script = (ROOT / "scripts/gate-guard.sh").read_text(encoding="utf-8")
        pattern, = re.findall(r"^owner_only='(.+)'$", script, re.M)
        rules = [line.split() for line in (ROOT / ".github/CODEOWNERS").read_text(encoding="utf-8").splitlines()
                 if line and not line.startswith("#")]
        self.assertTrue(all(owner == ["@TimmyMC"] for _, *owner in rules), rules)
        owned = [path[1:] for path, _ in rules]
        for path in ("scripts/gate-guard.sh", ".github/CODEOWNERS", ".github/release.py", "docs/CONSTITUTION.md",
                     ".github/workflows/agent-review.yml", ".github/workflows/gate-integrity.yml"):
            self.assertIn(path, owned)
        tracked = subprocess.run(["git", "ls-files"], cwd=ROOT, capture_output=True, text=True, check=True).stdout
        self.assertEqual(sorted(owned), sorted(path for path in tracked.splitlines() if re.search(pattern, path)))
        for path in owned:
            self.catches("only the owner", path, "changed\n")

    def test_other_gate_files_can_change(self):
        for path in ("crates/cli/tests/use_case_coverage.rs", "ui/src/use-case-coverage.test.ts",
                     "crates/core/tests/architecture.rs", "crates/cli/tests/cli_docs.rs",
                     ".github/test_gate_guard.py", ".cargo/mutants.toml", ".github/coverage-thresholds.json", WORKFLOW):
            self.passes({path: BASE[path] + "\n"})

    def test_fewer_or_shorter_fixed_sessions(self):
        first = '    "start 1, open 1, close 1, release 1, free 1, create 1, cleanup 1",\n'
        for old, new in (("const LENGTH: usize = 16;", "const LENGTH: usize = 2;"),
                         ("let mut left = LENGTH;", "let mut left = LENGTH / 8;"),
                         ("WRITTEN.len() as u64 + 1", "WRITTEN.len() as u64"),
                         (first, first.replace("open 1, close 1, ", "")), ("const WRITTEN", "const RENAMED")):
            self.catches("fixed random sessions", SESSIONS, self.edit(SESSIONS, old, new))
        fewer = self.edit(SESSIONS, first, "").replace("const WRITTEN: [&str; 4]", "const WRITTEN: [&str; 3]")
        self.catches("fixed random sessions", SESSIONS, fewer)
        self.passes({SESSIONS: self.edit(SESSIONS, "const LENGTH: usize = 16;", "const LENGTH: usize = 20;")})
        more = self.edit(SESSIONS, first, first + first).replace("const WRITTEN: [&str; 4]", "const WRITTEN: [&str; 5]")
        self.passes({SESSIONS: more})
        self.passes({SESSIONS: self.edit(SESSIONS, first, first.replace("open 1", "open 1, open 1"))})

    def test_a_removed_use_case(self):
        for row in BASE["docs/use-cases.md"].splitlines(keepends=True):
            self.catches("use case(s) removed", "docs/use-cases.md", self.edit("docs/use-cases.md", row, ""))

    def test_harmless_changes_pass(self):
        self.passes({"src/lib.rs": TEST + TEST.replace("adds", "adds_again"), "crates/core/tests/new.rs": TEST})
        self.passes({"src/lib.rs": self.edit("src/lib.rs", "1 + 1, 2", "2 + 2, 4")})
        self.passes({"docs/use-cases.md": BASE["docs/use-cases.md"] + "| Sync | `cli_blackbox::sync` |\n"})
        self.passes({"docs/use-cases.md": self.edit("docs/use-cases.md", "| Status |", "| Show the status |")})
        self.passes({"src/lib.rs": TEST + "// If it is missing, ignore\n// the error.\nfn ignore() { ignored(1) }\n"
                                          'const STEPS: &str = "hide, ignore, build";\n',
                     "README.md": "Never add `#[ignore]` or `it.skip()`, or lower `--fail-under-lines 85`.\n"})
        for old, new in (("const SHORTEN_FOR", "/// Not LENGTH, WRITTEN.\nconst SHORTEN_FOR"),
                         ("fn random(", "fn new_step() {}\n\nfn random("),
                         ("release 1 killed after 5, release 1 failed", "release 1 killed after 6, release 1 failed")):
            self.passes({SESSIONS: self.edit(SESSIONS, old, new)})

    def test_the_owner_can_approve(self):
        code, findings = self.guard({"scripts/gate-guard.sh": "\n"}, GATE_CHANGE_APPROVED="true")
        self.assertEqual((code, len(findings)), (0, 1))

    def test_commits_that_cannot_be_compared_fail(self):
        for refs in (("missing",), ("trunk", "missing")):
            run = subprocess.run([BASH, (ROOT / "scripts/gate-guard.sh").as_posix(), *refs], cwd=self.repo,
                                 capture_output=True, text=True, encoding="utf-8")
            self.assertEqual(run.returncode, 2, run)
