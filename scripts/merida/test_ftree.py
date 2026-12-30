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
        nxt = self.repo.git("rev-parse", "release/next")
        tree["generated"] = "T"
        self.assertEqual(tree["long_lived"]["release/next"], {"tip": nxt, "built": []})
        full, slim = ftree.render(tree)
        head = f"computed T tips {tree['hash']}\n"
        self.assertEqual(
            full,
            head + f"release/next  [root]  {nxt[:8]}\n"
            "├─ feat/solo-one  [todo, in all]  feat: solo\n"
            "│  └─ feat/dep-two  [todo, in all]  feat: dep\n"
            "├─ fix/stale-three  [landed (copy)]  fix: stale\n"
            "├─ features/all  [combined]  2 of 3 open features\n"
            "└─ release/current  [not created]\n",
        )
        self.assertEqual(
            slim,
            head + f"release/next  [root]  {nxt[:8]}\n"
            "├─ feat/solo-one  [todo, in all]\n"
            "│  └─ feat/dep-two  [todo, in all]\n"
            "├─ fix/stale-three  [landed (copy)]\n"
            "├─ features/all  [combined]\n"
            "└─ release/current  [not created]\n",
        )

    def test_planned_tree(self):
        self.maxDiff = None
        # origin/release/next gets an amended -x copy of feat/late-land; local release/next stays behind
        origin = Path(self.tmp.name) / "origin.git"
        self.repo.git("init", "-q", "--bare", str(origin))
        self.repo.git("remote", "add", "origin", str(origin))
        self.repo.git("push", "-q", "origin", "release/next")
        self.repo.git("checkout", "-q", "-b", "feat/late-land")
        late = self.repo.commit("late.txt", message="feat: late")
        self.repo.git("push", "-q", "origin", "feat/late-land")
        self.repo.git("checkout", "-q", "release/next")
        self.repo.git("cherry-pick", "-x", late)
        (self.repo.path / "late.txt").write_text("amended\n")
        self.repo.git("commit", "-q", "-a", "--amend", "--no-edit")
        self.repo.git("push", "-q", "origin", "release/next")
        self.repo.git("reset", "-q", "--hard", "HEAD~1")
        tree = self.build(use_cache=False)
        origin_next = self.repo.git("rev-parse", "origin/release/next")
        items = [{"name": "dark-mode", "kind": "idea"}]
        expected = (
            "release/planned\t[incoming]\n"
            "\tfeat/solo-one\t[todo]\n"
            "\t\tfeat/dep-two\t[todo]\n"
            "\tdark-mode\t[idea]\n"
            f"release/next\t[{origin_next[:8]}]\n"
            "\tfeat/late-land\t[landed (copy)]\n"
            "\tfix/stale-three\t[landed (copy)]\n"
            "release/current\t[not created]\n"
        )
        self.assertEqual(ftree.render_planned(tree, items=items), expected)
        tones = ["white", "white", "white", "white", "gray", "gray", "gray", "white"]
        codes = {"white": "\x1b[97m", "gray": "\x1b[38;5;250m", "green": "\x1b[92m"}
        colored = ""
        for line, tone in zip(expected.splitlines(), tones):
            code = codes["green"] if line.startswith("\tfeat/solo-one\t") else codes[tone]
            colored += f"{code}{line}\x1b[0m\n"
        self.assertEqual(ftree.render_planned(tree, items=items, cursor=["feat/solo-one"], color=True), colored)

    def test_second_run_makes_no_per_branch_git_calls(self):
        first = self.build()
        self.assertTrue(ftree.PER_BRANCH_CALLS)
        second = self.build()
        self.assertEqual(ftree.PER_BRANCH_CALLS, [])
        self.assertEqual(second, first)

    def test_check_warnings(self):
        for name, setup, expected in [
            ("local-only", lambda: None, ("feat/solo-one", "local-only")),
            ("landed-copy", lambda: None, ("fix/stale-three", "landed-copy")),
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
