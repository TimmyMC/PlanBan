"""Release policy shared by the trusted PR check and trunk."""
import json
import os
import re
import subprocess
import sys
import tomllib

BUMPS = ('semver:patch', 'semver:minor', 'semver:major')


def label(title, names):
    existing = set(names).intersection(BUMPS)
    if len(existing) > 1:
        raise ValueError('Choose exactly one semver label')
    match = re.match(r'^(\w+)(?:\([^)]+\))?(!?):', title)
    if match and match[2]:
        if existing and 'semver:major' not in existing:
            raise ValueError('Breaking PR title requires semver:major')
        return 'semver:major'
    if existing:
        return existing.pop()
    return 'semver:minor' if match and match[1] == 'feat' else 'semver:patch'


def program(paths):
    for path in paths:
        if path in ('Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml', '.cargo/config.toml'):
            return True
        if re.match(r'^crates/(cli|core)/(Cargo\.toml$|build\.rs$|src/|assets/|migrations/)', path):
            if not re.search(r'/(tests|snapshots)/|(?:/|_)(tests|snapshots)\.rs$|\.md$', path):
                return True
    return False


def version(value):
    if not re.fullmatch(r'(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)', value):
        raise ValueError(value)
    return tuple(map(int, value.split('.')))


def next_version(previous, labels, floor='0.1.0'):
    if not labels:
        return None
    if not previous:
        return floor
    major, minor, patch = version(previous)
    if major and 'semver:major' in labels:
        candidate = major + 1, 0, 0
    elif set(labels).intersection(BUMPS[1:]):
        candidate = major, minor + 1, 0
    else:
        candidate = major, minor, patch + 1
    return '.'.join(map(str, max(candidate, version(floor))))


def run(*args):
    return subprocess.check_output(args, text=True).strip()


def api(path, *args):
    return json.loads(run('gh', 'api', 'repos/' + os.environ['GITHUB_REPOSITORY'] + '/' + path, *args))


def changed(revision):
    return program(run('git', 'diff', '--no-renames', '--name-only', '-z', revision, '--').split('\0'))


def check_pr(number, head):
    if not changed('origin/trunk...' + head):
        return
    pr = api(f'pulls/{number}')
    names = [item['name'] for item in pr['labels']]
    chosen = label(pr['title'], names)
    if chosen not in names:
        api(f'issues/{number}/labels', '-f', 'labels[]=' + chosen)
    current = api(f'pulls/{number}')
    bumps = [x['name'] for x in current['labels'] if x['name'] in BUMPS]
    if current['title'] != pr['title'] or current['head']['sha'] != head or bumps != [chosen]:
        raise ValueError('PR changed or semver label missing')
    print(chosen)


MARKER = '<!-- clabby-release-v1 -->'


def owned_releases():
    pages = api('releases?per_page=100', '--paginate', '--slurp')
    return {r['tag_name']: r for page in pages for r in page
            if r['author']['login'] == 'github-actions[bot]' and r['body'] == MARKER
            and re.fullmatch(r'v\d+\.\d+\.\d+', r['tag_name'])}


def obsolete(tags):
    seen = set()
    for i, tag in enumerate(sorted(tags, key=lambda t: version(t[1:]), reverse=True)):
        major = version(tag[1:])[0]
        if i >= 10 and major in seen:
            yield tag
        seen.add(major)


def plan():
    head = os.environ['GITHUB_SHA']
    ci = api('actions/runs/' + str(int(os.environ['RUN_ID'])))
    if (ci['path'] != '.github/workflows/ci-complete.yml' or ci['head_branch'] != 'trunk'
            or ci['event'] not in ('push', 'workflow_dispatch') or ci['status'] != 'completed'
            or ci['head_sha'] != head or api('git/ref/heads/trunk')['object']['sha'] != head):
        return
    jobs = api(f"actions/runs/{ci['id']}/jobs?per_page=100")['jobs']
    if not any(j['name'] == 'CI complete' and j['conclusion'] == 'success' for j in jobs):
        raise ValueError('Missing green CI complete check')

    releases = owned_releases()
    previous = max((t[1:] for t, r in releases.items() if not r['draft']), key=version, default=None)
    # Bootstrap from the merge introducing this workflow, even if its CI was superseded.
    base = 'v' + previous if previous else run(
        'git', 'log', '--diff-filter=A', '--format=%H', '--', '.github/workflows/release.yml') + '^'
    run('git', 'merge-base', '--is-ancestor', base, head)
    labels = []
    for sha in run('git', 'rev-list', '--first-parent', f'{base}..{head}').splitlines():
        if not changed(sha + '^..' + sha):
            continue
        if not previous:
            labels.append('semver:patch')  # first release uses the workspace floor
            break
        prs = [p for p in api(f'commits/{sha}/pulls') if p['merge_commit_sha'] == sha
               and p['base']['ref'] == 'trunk' and p['merged_at']]
        if len(prs) != 1:
            raise ValueError(f'Expected one squash PR for {sha}')
        pr = prs[0]
        names = [x['name'] for x in pr['labels']]
        chosen = label(pr['title'], names)
        if chosen not in names:
            raise ValueError(f'Missing semver label for {sha}')
        labels.append(chosen)
    with open('Cargo.toml', 'rb') as f:
        floor = tomllib.load(f)['workspace']['package']['version']
    version(floor)
    candidate = next_version(previous, labels, floor)
    if candidate:
        # Referencing a missing GitHub environment would create it unrestricted.
        rules = api('environments/release/deployment-branch-policies')
        if rules['total_count'] != 1 or any(
                p['type'] != 'branch' or p['name'] != 'trunk' for p in rules['branch_policies']):
            raise ValueError('Restrict the release environment to the trunk branch')
        print('version=' + candidate)
    elif previous and run('git', 'rev-parse', base + '^{commit}') == head:
        print('verify=v' + previous)


def prepare(tag, release, target, head):
    # Re-running only failed jobs reuses the plan made before publication.
    if release and not release['draft'] and target == head:
        return ''
    if target or (release and not release['draft']):
        raise ValueError(f'Cannot reuse {tag}')
    if release:
        subprocess.run(['gh', 'api', '-X', 'DELETE', release['url']], check=True)
    return MARKER


if __name__ == '__main__':
    command = sys.argv[1]
    if command == 'label':
        check_pr(*sys.argv[2:])
    elif command == 'plan':
        plan()
    elif command == 'prune':
        releases = owned_releases()
        for tag in obsolete(t for t, r in releases.items() if not r['draft'] and r['immutable']):
            subprocess.run(['gh', 'api', '-X', 'DELETE', releases[tag]['url']], check=True)
    elif command == 'draft':
        tag = sys.argv[2]
        target = run('git', 'tag', '--list', tag) and run('git', 'rev-parse', tag + '^{commit}')
        print(prepare(tag, owned_releases().get(tag), target, os.environ['GITHUB_SHA']))
