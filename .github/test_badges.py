import json
import os
import re
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import badges


class Score(unittest.TestCase):
    def score(self, *parts):
        with tempfile.TemporaryDirectory() as folder:
            for n, part in enumerate(parts):
                if part:
                    out = Path(folder) / f"mutants-out-{n}"
                    out.mkdir()
                    result = dict(zip(("caught", "timeout", "missed", "unviable"), part))
                    (out / "outcomes.json").write_text(json.dumps(result), encoding="utf-8")
            return badges.mutation_score(folder, len(parts))

    def test_all_parts_count_together_and_unviable_mutants_do_not(self):
        self.assertEqual(self.score((60, 1, 3, 20), (30, 5, 1, 9), (0, 0, 0, 4)), 96)

    def test_a_missing_part_gives_no_score(self):
        with self.assertRaises(FileNotFoundError):
            self.score((60, 1, 3, 20), None)

    def test_no_mutants_give_no_score(self):
        with self.assertRaises(ValueError):
            self.score((0, 0, 0, 4), (0, 0, 0, 0))

    def test_a_badge_shows_a_whole_percentage(self):
        self.assertEqual(badges.badge("mutation", 95.75),
                         {"schemaVersion": 1, "label": "mutation", "message": "96%", "color": "brightgreen"})
        self.assertEqual(badges.badge("coverage", 0)["color"], "red")


class Publish(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        # Not from this checkout: its pre-push hook would run all of CI.
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(folder.name)
        self.remote = str(Path(folder.name) / "remote")
        subprocess.run(["git", "init", "--quiet", "."], check=True)
        subprocess.run(["git", "init", "--quiet", "--bare", self.remote], check=True)

    def published(self):
        def git(*args):
            return subprocess.check_output(["git", "-C", self.remote, *args], text=True)
        names = git("ls-tree", "--name-only", badges.BRANCH).split()
        return {name: json.loads(git("show", f"{badges.BRANCH}:{name}"))["message"] for name in names}

    def test_a_new_number_keeps_the_other(self):
        badges.publish("coverage", 91.2, self.remote)
        badges.publish("mutation", 96, self.remote)
        self.assertEqual(self.published(), {"coverage.json": "91%", "mutation.json": "96%"})
        badges.publish("coverage", 92, self.remote)
        self.assertEqual(self.published(), {"coverage.json": "92%", "mutation.json": "96%"})

    def test_both_at_once_keep_both(self):
        for first in (True, False):
            with self.subTest(branch_is_new=first):
                run, other = subprocess.run, [True]

                def push_after_the_other(command, **options):
                    if command[1] == "push" and other:
                        other.clear()
                        badges.publish("mutation", 96 if first else 97, self.remote)
                    return run(command, **options)
                with patch("badges.subprocess.run", push_after_the_other), patch("badges.time.sleep"):
                    badges.publish("coverage", 91 if first else 92, self.remote)
                self.assertEqual(self.published(), {"coverage.json": "91%" if first else "92%",
                                                    "mutation.json": "96%" if first else "97%"})


class Workflows(unittest.TestCase):
    def test_every_part_of_the_mutation_run_is_counted(self):
        workflow = (Path(__file__).parent / "workflows/mutants.yml").read_text(encoding="utf-8")
        shards = re.search(r"shard: \[([\d, ]+)\]", workflow)[1].split(",")
        self.assertIn(f"badges.py mutation parts {len(shards)}\n", workflow)
