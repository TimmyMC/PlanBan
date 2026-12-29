import unittest

from release import label


class ReleaseTests(unittest.TestCase):
    def test_title_only_supplies_missing_label(self):
        for title, expected in [('feat: board', 'minor'), ('feat(cli)!: remove', 'major'),
                                ('fix!: break', 'major'), ('docs: feat!', 'patch')]:
            self.assertEqual(label(title, []), 'semver:' + expected)
            self.assertEqual(label(title, ['other', 'semver:patch']), 'semver:patch')
        with self.assertRaises(ValueError):
            label('feat: board', ['semver:minor', 'semver:major'])

    def test_release_range(self):
        from release import next_version, program
        self.assertEqual(next_version(None, ['semver:major']), '0.1.0')
        self.assertEqual(next_version('0.3.1', ['semver:patch', 'semver:minor']), '0.4.0')
        self.assertEqual(next_version('0.4.2', ['semver:major']), '0.5.0')
        self.assertEqual(next_version('1.4.2', ['semver:major']), '2.0.0')
        self.assertEqual(next_version('0.4.2', ['semver:patch'], '1.0.0'), '1.0.0')
        self.assertEqual(next_version('1.4.2', ['semver:patch']), '1.4.3')
        self.assertIsNone(next_version('1.4.2', []))
        self.assertFalse(program(['docs/a', 'crates/cli/tests/foo.rs', '.github/workflows/a.yml',
                                  'crates/core/src/tests.rs', 'crates/cli/src/board/tests/x.rs']))
        self.assertTrue(program(['README.md', 'crates/core/migrations/v/up.sql']))
        self.assertTrue(program(['crates/cli/src/lib.rs']))

    def test_snapshots_are_tests(self):
        from release import program
        self.assertFalse(program(['crates/cli/src/board/phone/snapshots.rs',
                                  'crates/cli/src/board/phone/snapshots/light.png']))

    def test_repeated_publication_and_retention(self):
        from release import prepare, obsolete
        published = {'draft': False}
        self.assertEqual(prepare('v1.0.0', published, 'abc', 'abc'), '')
        for release in (published, None):
            with self.assertRaises(ValueError):
                prepare('v1.0.0', release, 'abc', 'def')
        tags = ['v0.1.0', 'v0.2.0'] + [f'v1.0.{i}' for i in range(11)]
        self.assertEqual(set(obsolete(tags)), {'v0.1.0', 'v1.0.0'})
