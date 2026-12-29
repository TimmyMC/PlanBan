#!/usr/bin/env bash
#
# Gate guard (Constitution §9). Fails a PR that clearly *loosens* the tests or gates, or
# changes the files that only the owner may approve, until the owner approves it with a PR
# review. That is an identity, not a label that the PR's author could apply. Claude's review
# judges everything that a pattern can't see (docs/agent-pipeline.md#gates).
#
# It only reads the diff, so it needs no toolchain and never runs code from the PR. In CI,
# trunk's copy of this script judges the PR (.github/workflows/gate-integrity.yml).
#
#   Usage:  scripts/gate-guard.sh <base-ref> [<head>]   # e.g. origin/trunk; the default head is HEAD
#   Env:    GATE_CHANGE_APPROVED=true                   # set by CI from an owner approving review
#
#   Exit 0 = nothing found, or the owner approved it.
#   Exit 1 = found something and not approved.
#   Exit 2 = could not compare the commits.
#
# Run it locally before pushing:  scripts/gate-guard.sh origin/trunk
set -uo pipefail
export LC_ALL=C # otherwise grep stops at the first byte that is not UTF-8

BASE="${1:-origin/trunk}"
HEAD="${2:-HEAD}"
APPROVED="${GATE_CHANGE_APPROVED:-false}"

# Without both commits every diff below would be empty, which looks harmless.
HEAD="$(git rev-parse --verify --quiet "$HEAD^{commit}")" &&
  base_commit="$(git merge-base "$BASE" "$HEAD")" ||
  { echo "Gate guard: can't compare ${2:-HEAD} with $BASE." >&2; exit 2; }
range="${base_commit}...${HEAD}"
# Line-level heuristics scan everything *except* this script and its tests — otherwise
# the pattern literals in them (`.only(`, `fail-under-lines`, …) match themselves. Markdown
# only talks about checks.
scan=(':(exclude)*.md' ':(exclude)scripts/gate-guard.sh' ':(exclude).github/test_gate_guard.py')
# The diff of these pathspecs, also of files that Git takes for binary.
diff_of() { git diff --text "$range" -- "$@" | tr -d '\000'; }
scan_diff="$(diff_of "${scan[@]}")"
removed_lines="$(printf '%s\n' "$scan_diff" | grep -E '^-[^-]' || true)"   # without the '---' header
added_lines="$(printf '%s\n' "$scan_diff"   | grep -E '^\+[^+]' || true)"  # without the '+++' header
changed_files="$(git diff --no-renames --name-only "$range" || true)"      # with a moved file's old name
deleted_files="$(git diff --diff-filter=D --name-only "$range" || true)"

findings=()
add() { findings+=("$1"); }
cnt() { printf '%s\n' "$1" | grep -cE "$2" 2>/dev/null || true; }
# Whether a removed line of the diff on stdin has no added line to match it: the same text in
# the same order, apart from its indentation, with no lower number. So a moved line or a raised
# number is fine. A number after `/` or `-` can loosen when it rises, so it may not change.
loosened() { awk '
  {
    side = substr($0, 1, 1); rest = substr($0, 2); gsub(/^[ \t]+|[ \t\r]+$/, "", rest)
    shape = numbers = ""
    while (match(rest, /[0-9]+(\.[0-9]+)?/)) {
      before = substr(rest, 1, RSTART - 1); number = substr(rest, RSTART, RLENGTH)
      rest = substr(rest, RSTART + RLENGTH)
      if (before ~ /[-\/] *$/) { shape = shape before number; continue }
      shape = shape before "#"; numbers = numbers " " number
    }
    shape = shape rest
    if (side == "-") { old[shape, ++olds[shape]] = numbers } else { new[shape, ++news[shape]] = numbers }
  }
  END {
    for (shape in olds) for (i = 1; i <= olds[shape]; i++) {
      if (i > news[shape]) exit 0
      n = split(old[shape, i], was, " "); split(new[shape, i], is, " ")
      for (j = 1; j <= n; j++) if (is[j] + 0 < was[j] + 0) exit 0
    }
    exit 1
  }'
}

# 1) Deleted test files — the bluntest way to make a failing test "pass".
while IFS= read -r f; do
  [ -z "$f" ] && continue
  case "$f" in
    *.spec.ts|*.test.ts|*.test.tsx|*_test.rs) add "deleted test file: $f" ;;
    */tests/*|*test*.rs|docs/cli/*.md)        add "deleted test file: $f" ;;
    *.test.mjs|*/test_*.py)                   add "deleted test file: $f" ;;
  esac
done <<< "$deleted_files"
# These only work in their place, so moving one away counts too.
while IFS= read -r f; do
  case "$f" in
    .github/workflows/*|.github/coverage-thresholds.json|.cargo/mutants.toml) add "deleted gate file: $f" ;;
  esac
done < <(git diff --no-renames --diff-filter=D --name-only "$range")

# 2) Net removal of tests/assertions across the diff (removed more than added).
markers='#\[(tokio::)?test\]|\bfn test_|\bit\(|\btest\(|\bassert(_eq|_ne)?!|\bexpect\(|toEqual|toBe\('
r=$(cnt "$removed_lines" "$markers"); a=$(cnt "$added_lines" "$markers")
if [ "$r" -gt "$a" ]; then add "net removal of tests/assertions (-$r added back +$a)"; fi

# The same for the CI scripts' own tests, also the guard's, which the scan leaves out.
python_tests="$(diff_of '*test_*.py')"
r=$(cnt "$python_tests" '^-[[:space:]]*def test_'); a=$(cnt "$python_tests" '^\+[[:space:]]*def test_')
if [ "$r" -gt "$a" ]; then add "net removal of Python tests (-$r added back +$a)"; fi

# 3) Added skip / disable / focus markers (a focused `.only` silently skips the rest).
#    In Rust, `.skip(` is an iterator's method, except in a file that uses trycmd, where it can
#    skip transcripts.
skips='xfail|\.only\(|continue-on-error:[[:space:]]*true|if:[[:space:]]*false'
skip_scan=("${scan[@]}")
while IFS= read -r f; do
  skip_scan+=(":(exclude,literal)$f")
done < <(git grep -LE 'trycmd|TestCases' "$HEAD" -- '*.rs' | cut -d: -f2-)
skip_calls="$(diff_of "${skip_scan[@]}" | grep -E '^\+[^+]' || true)"
s=$(($(cnt "$added_lines" "$skips") + $(cnt "$skip_calls" '\.skip\(|\bit\.skip|\btest\.skip|describe\.skip')))
if [ "$s" -gt 0 ]; then add "added $s test-skip/disable marker(s): .skip/.only/continue-on-error/if:false"; fi
# Rust's `ignore`, also with a reason or inside a `cfg_attr`, which can span lines.
# Strings and comments are dropped first; the `/` finds a file where one came right before.
ignore='(^|[[,/])[[:space:]]*ignore[[:space:]]*([]=),]|$)'
s="$(diff_of '*.rs' | grep -E '^\+[^+]' | cut -c2- |
  sed -E 's/"([^"\\]|\\.)*"//g; s@/\*([^*]|\*[^/])*\*/@@g; s@//.*@@' | grep -cE "$ignore" || true)"
if [ "$s" -gt 0 ]; then add "added $s test-skip/disable marker(s): #[ignore]"; fi

# Whether a line that matches $1 was loosened. What CI runs only counts as moved if it is still
# in a workflow or script.
loosened_line() {
  diff_of .github scripts "${scan[@]}" | grep -E "^[-+].*($1)" | loosened ||
    diff_of "${scan[@]}" ':(exclude).github' ':(exclude)scripts' | grep -E "^[-+].*($1)" | loosened
}

# 4) A coverage or strictness threshold lowered or removed.
threshold_re='(fail-under-lines|--fail-under|fail_under|coverageThreshold|thresholds:)'
if loosened_line "$threshold_re" ||
  diff_of .github/coverage-thresholds.json | grep -E '^[-+].*:[[:space:]]*[0-9]' | loosened; then
  add "a coverage/strictness threshold was lowered or removed"
fi

# 5) Removed strictness flags (warnings-as-errors, format/lint checks).
strictness_re='\-D warnings|deny\(warnings\)|--check|--frozen-lockfile'
if loosened_line "$strictness_re"; then
  add "removed a strictness flag (-D warnings / deny(warnings) / --check / --frozen-lockfile)"
fi

# 6) Files that only the owner may approve: the reviewer, this guard and the rules they enforce.
#    .github/CODEOWNERS has the same list, and a test compares them.
owner_only='^(\.github/(CODEOWNERS|ci_policy\.py|release\.py|workflows/(agent-review|gate-integrity)\.yml)|scripts/gate-guard\.sh|docs/CONSTITUTION\.md)$'
while IFS= read -r f; do
  add "only the owner may approve a change to $f"
done < <(printf '%s\n' "$changed_files" | grep -E "$owner_only")

# 7) Use cases dropped from the registry. Several can share a test, so this counts them. Editing
#    the rest of a row is fine.
use_cases() { git show "$1:docs/use-cases.md" 2>/dev/null | grep -E '^[[:space:]]*\|' | grep -oE '`(flow/|api/|[a-z_]+::)[^`]*`' | sort; }
if [ -n "$(comm -23 <(use_cases "$base_commit") <(use_cases "$HEAD"))" ]; then
  add "use case(s) removed from docs/use-cases.md"
fi

# 8) Fewer or shorter fixed random sessions. Compares each line that uses these constants,
#    and of the written sessions only how many steps they have.
sessions='crates/cli/tests/random_sessions.rs'
fixed_sessions() {
  git show "$1:$sessions" 2>/dev/null | sed -nE -e '/^ *\/\//d' \
    -e '/^const WRITTEN/,/^\];/{/^ /s/[^",]//g;p;d;}' -e '/LENGTH|WRITTEN/{s/^ +//;p;}' |
    awk '/^[",]+$/ { print "steps", length($0); next } 1'
}
if loosened < <(diff <(fixed_sessions "$base_commit") <(fixed_sessions "$HEAD") | sed -nE 's/^< /-/p;s/^> /+/p'); then
  add "fewer or shorter fixed random sessions"
fi

if [ "${#findings[@]}" -eq 0 ]; then
  echo "Gate guard: nothing found."
  exit 0
fi

echo "Gate guard findings:"
printf '  - %s\n' "${findings[@]}"

if [ "$APPROVED" = "true" ]; then
  echo
  echo "✔ Owner gate approval is present — the owner accepted this gate change. Allowing."
  exit 0
fi

cat <<'MSG'

❌ Only the repository owner can accept this, by approving the PR with a review.
   Otherwise, restore the test or gate that was removed or loosened.
MSG
exit 1
