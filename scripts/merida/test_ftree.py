#!/usr/bin/env python3
"""Tests for scripts/merida/ftree.py on a throwaway git repo.

Run: python3 scripts/merida/test_ftree.py  (or: make ftree-gates)
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import ftree  # noqa: E402  (the tool under test)

IDENTITY = {
    "GIT_AUTHOR_NAME": "t",
    "GIT_AUTHOR_EMAIL": "t@example.invalid",
    "GIT_COMMITTER_NAME": "t",
    "GIT_COMMITTER_EMAIL": "t@example.invalid",
    "GIT_AUTHOR_DATE": "2026-01-01T00:00:00Z",
    "GIT_COMMITTER_DATE": "2026-01-01T00:00:00Z",
}


class Repo:
    def __init__(self, path):
        self.path = Path(path)

    def git(self, *args):
        out = subprocess.run(
            ["git", "-C", str(self.path), *args],
            check=True,
            capture_output=True,
            text=True,
            env={**os.environ, **IDENTITY},
        )
        return out.stdout.strip()

    def commit(self, filename, body="", message="chore: change"):
        (self.path / filename).write_text(f"{message}\n")
        self.git("add", filename)
        self.git("commit", "-m", message + (f"\n\n{body}" if body else ""))
        return self.git("rev-parse", "HEAD")


def make_repo(root):
    root.mkdir()
    repo = Repo(root)
    repo.git("init", "-q", "-b", "release/next")
    repo.commit("base.txt", message="chore: base")
    repo.git("branch", "features/all")
    # solo feature, copied into features/all with -x
    repo.git("checkout", "-q", "-b", "feat/solo-one")
    solo = repo.commit("solo.txt", message="feat: solo")
    repo.git("checkout", "-q", "features/all")
    repo.git("cherry-pick", "-x", solo)
    # dependent feature, stacked on solo with a trailer
    repo.git("checkout", "-q", "feat/solo-one")
    repo.git("checkout", "-q", "-b", "feat/dep-two")
    repo.commit("dep.txt", body="depends-on: feat/solo-one", message="feat: dep")
    # stale branch: its commit is patch-equal to a commit that landed on release/next
    repo.git("checkout", "-q", "release/next")
    repo.git("checkout", "-q", "-b", "fix/stale-three")
    stale = repo.commit("stale.txt", message="fix: stale")
    repo.git("checkout", "-q", "release/next")
    repo.commit("next.txt", message="chore: next moves")
    repo.git("cherry-pick", stale)
    repo.git("checkout", "-q", "release/next")
    return repo


class FtreeTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.repo = make_repo(Path(self.tmp.name) / "repo")
        self.root = str(self.repo.path)

    def build(self, **kwargs):
        ftree.GIT_CALLS.clear()
        ftree.PER_BRANCH_CALLS.clear()
        return ftree.build(self.root, None, None, **kwargs)

    def test_tree_and_slim_view(self):
        self.maxDiff = None
        tree = self.build()
        solo = self.repo.git("rev-parse", "feat/solo-one")
        dep = self.repo.git("rev-parse", "feat/dep-two")
        stale = self.repo.git("rev-parse", "fix/stale-three")
        base = self.repo.git("rev-parse", "features/all~1")
        copy = self.repo.git("rev-parse", "features/all")
        nxt = self.repo.git("rev-parse", "release/next")
        tree["generated"] = "T"
        common = {
            "base": {"ref": "release/next", "computed": True},
            "behind": 2,
            "pushed": "local-only",
            "local": True,
            "depends_declared": False,
            "overlap_files": [],
            "merged_next": False,
            "built": [],
            "worktree": None,
            "note": "",
            "verified": "",
            "retire": False,
            "last_commit": "2026-01-01T00:00:00Z",
        }
        self.assertEqual(
            tree["features"],
            [
                {**common, "name": "feat/dep-two", "tip": dep, "base": {**common["base"], "sha": base}, "ahead": 2,
                 "depends_on": ["feat/solo-one"], "depends_declared": True, "depends_actual": "feat/solo-one",
                 "in_all": {"state": "partial", "patch_id": tree["features"][1]["in_all"]["patch_id"],
                            "branch_commit": solo, "copy_of": copy}, "status": "todo", "group": "dependent"},
                {**common, "name": "feat/solo-one", "tip": solo, "base": {**common["base"], "sha": base}, "ahead": 1,
                 "depends_on": [], "depends_actual": None, "status": "todo", "group": "in features/all",
                 "in_all": {"state": "copy", "patch_id": tree["features"][1]["in_all"]["patch_id"],
                            "branch_commit": solo, "copy_of": copy}},
                {**common, "name": "fix/stale-three", "tip": stale, "base": {**common["base"], "sha": base}, "ahead": 1,
                 "depends_on": [], "depends_actual": None, "in_all": {"state": "absent"}, "status": "stale",
                 "group": "stale"},
            ],
        )
        self.assertEqual(tree["long_lived"]["release/next"], {"tip": nxt, "built": []})
        _, slim = ftree.render(tree)
        self.assertEqual(
            slim,
            f"computed T tips {tree['hash']}\n"
            "release/next [root]\nfeatures/all [root]\nrelease/current [root] not created\n"
            "## in features/all\nfeat/solo-one [todo]\n## dependent\nfeat/dep-two [todo]\n## stale\nfix/stale-three [stale]\n",
        )

    def test_second_run_makes_no_per_branch_git_calls(self):
        first = self.build()
        self.assertTrue(ftree.PER_BRANCH_CALLS)
        second = self.build()
        self.assertEqual(ftree.PER_BRANCH_CALLS, [])
        self.assertEqual(second, first)

    def test_check_warnings(self):
        for name, setup, expected in [
            ("local-only", lambda: None, ("feat/solo-one", "local-only")),
            ("stale", lambda: None, ("fix/stale-three", "stale")),
            ("name-lint", lambda: self.repo.git("branch", "Bad_Name", "feat/solo-one"), ("Bad_Name", "name-lint")),
            ("not-self-contained", self.add_stacked, ("feat/stacked-four", "not-self-contained")),
            ("undeclared-dep", self.add_overlap, ("feat/overlap-five", "undeclared-dep")),
            ("dirty", self.add_dirty, ("feat/dirty-six", "dirty")),
        ]:
            with self.subTest(name):
                setup()
                found = {(w["branch"], w["code"]) for w in self.build(use_cache=False)["warnings"]}
                self.assertIn(expected, found)

    def add_stacked(self):
        self.repo.git("checkout", "-q", "-b", "feat/stacked-four", "feat/dep-two")
        self.repo.commit("stacked.txt", message="feat: stacked")
        self.repo.git("checkout", "-q", "release/next")

    def add_overlap(self):
        self.repo.git("checkout", "-q", "-b", "feat/overlap-five", "release/next")
        self.repo.commit("solo.txt", message="feat: overlap")
        self.repo.git("checkout", "-q", "release/next")

    def add_dirty(self):
        wt = Path(self.tmp.name) / "wt"
        self.repo.git("worktree", "add", "-q", str(wt), "-b", "feat/dirty-six", "release/next")
        (wt / "scratch.txt").write_text("x\n")


if __name__ == "__main__":
    unittest.main()
