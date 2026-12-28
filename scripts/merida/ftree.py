#!/usr/bin/env python3
"""Compute the features tree (ftree) from git: the truth is git, the view is computed.

Reads local branches and origin tracking refs, compares each against release/next and
features/all, reads worktrees and drop BUILD.txt files, merges in the judgment notes from
docs/ftree-notes.toml, and writes ftree.md, ftree-slim.md, ftree-planned.md and ftree.json.

Run: python3 scripts/merida/ftree.py [--check] [--json] [--no-cache]   (or: make ftree / make ftree-check)
Planned view: python3 scripts/merida/ftree.py --planned [--cursor NAME] [--color[=auto|always|never]]
Tests: python3 scripts/merida/test_ftree.py   (or: make ftree-gates)
"""

from __future__ import annotations

import argparse
import datetime
import fnmatch
import hashlib
import json
import re
import subprocess
import sys
import tomllib
from pathlib import Path

SCHEMA = 3
NEXT = "release/next"
ALL = "features/all"
CURRENT = "release/current"
MAIN = "main"
LONG_LIVED = {NEXT, ALL, CURRENT, MAIN}
DEFAULT_UPSTREAM = ["port/*", "sebastian/*", "security*", "integ/upstream-*"]
NAME_RE = re.compile(r"^(feat|fix|test|docs|chore|refactor|perf)/[a-z0-9]+(-[a-z0-9]+)*$")
SNAPSHOT_RE = re.compile(r"^features-all-[a-z0-9]+(-[a-z0-9]+)*$")
OVERLAP_IGNORED = ("Cargo.lock", ".changes/")
STALE_DAYS = 14
PICKED_RE = re.compile(r"\(cherry picked from commit ([0-9a-f]{40})\)")
TRAILER_RE = re.compile(r"^depends-on:\s*(\S+)\s*$", re.IGNORECASE | re.MULTILINE)

GIT_CALLS: list[tuple[str, ...]] = []
PER_BRANCH_CALLS: list[tuple[str, ...]] = []


def git(repo, *args, per_branch=False, stdin=None, check=True):
    """The single adapter to the git CLI. Every call is recorded for the cache test."""
    GIT_CALLS.append(args)
    if per_branch:
        PER_BRANCH_CALLS.append(args)
    proc = subprocess.run(
        ["git", "-C", str(repo), *args], input=stdin, capture_output=True, text=True, errors="replace"
    )
    if check and proc.returncode != 0:
        raise RuntimeError(f"git {' '.join(args)} failed: {proc.stderr.strip()}")
    return proc.stdout if proc.returncode == 0 else None


def patch_ids(repo, patch_text):
    out = git(repo, "patch-id", "--stable", stdin=patch_text, per_branch=True)
    return [line.split() for line in out.splitlines() if line.strip()]


def list_refs(repo):
    local, origin, everything = {}, {}, []
    for line in git(repo, "for-each-ref", "--format=%(refname) %(objectname)").splitlines():
        ref, sha = line.split()
        everything.append(f"{ref} {sha}")
        if ref.startswith("refs/heads/"):
            local[ref[len("refs/heads/"):]] = sha
        elif ref.startswith("refs/remotes/origin/") and ref != "refs/remotes/origin/HEAD":
            origin[ref[len("refs/remotes/origin/"):]] = sha
    return local, origin, sorted(everything)


def list_worktrees(repo):
    text = git(repo, "worktree", "list", "--porcelain")
    trees = []
    for block in text.split("\n\n"):
        fields = dict(line.partition(" ")[::2] for line in block.splitlines() if line.strip())
        if not fields.get("worktree") or "prunable" in fields or "bare" in block.split():
            continue
        branch = fields.get("branch", "")
        trees.append({"path": fields["worktree"], "branch": branch.removeprefix("refs/heads/") or None})
    return text, trees


def read_drops(drops):
    found = []
    if not drops or not Path(drops).is_dir():
        return found
    for build in sorted(Path(drops).glob("*/BUILD.txt")):
        info = {"drop": build.parent.name}
        for line in build.read_text(errors="replace").splitlines():
            match = re.match(r"#\s*([a-z_]+):\s*(.*)", line)
            if match:
                info.setdefault(match.group(1), match.group(2).strip())
        built_at = info.get("built_at", "")
        where = "mbpro" if "mbpro" in built_at else "local" if "this machine" in built_at else "unknown"
        found.append(
            {
                "drop": info["drop"],
                "commit": info.get("commit", ""),
                "branch": info.get("branch", ""),
                "where": where,
                "tests": info.get("tests", ""),
            }
        )
    return found


def load_notes(path):
    if not path or not Path(path).is_file():
        return {"upstream": DEFAULT_UPSTREAM, "branches": {}, "planned": []}
    data = tomllib.loads(Path(path).read_text())
    return {
        "upstream": data.get("settings", {}).get("upstream", DEFAULT_UPSTREAM),
        "branches": data.get("branches", {}),
        "planned": data.get("planned", {}).get("items", []),
    }


def branch_facts(repo, name, tip, origin_tip, next_ref, all_tip, picked):
    """Everything git can say about one branch. Pure function of the tips and the next ref."""

    def g(*args, **kw):
        return git(repo, *args, per_branch=True, **kw)

    base = g("merge-base", next_ref, tip).strip()
    behind, ahead = (int(n) for n in g("rev-list", "--left-right", "--count", f"{next_ref}...{tip}").split())
    commits = g("rev-list", f"{next_ref}..{tip}").split()
    bodies = g("log", "--format=%H%x00%B%x01", f"{next_ref}..{tip}")
    trailers, subjects = [], {}
    for record in bodies.split("\x01"):
        sha, _, body = record.strip().partition("\x00")
        trailers.extend([sha, dep] for dep in TRAILER_RE.findall(body))
        if sha and body.strip():
            subjects[sha] = body.strip().splitlines()[0]
    files = sorted(set(g("log", "--format=", "--name-only", f"{next_ref}..{tip}").split()))
    next_cherry = [line.split()[0] for line in g("cherry", next_ref, tip).splitlines() if line.strip()]
    picked_sha_set, picked_subjects = picked
    landed = bool(commits) and (
        all(sign == "-" for sign in next_cherry)
        or all(sha in picked_sha_set or subjects.get(sha) in picked_subjects for sha in commits)
    )
    all_lines = [line.split() for line in g("cherry", "-v", ALL, tip).splitlines() if line.strip()]
    signs = {line[0] for line in all_lines}
    if ahead == 0:
        in_all = {"state": "merged"}
    elif not all_lines:
        in_all = {"state": "ancestor"}
    elif signs == {"-"}:
        in_all = {"state": "copy"}
    elif signs == {"+"}:
        in_all = {"state": "absent"}
    else:
        in_all = {"state": "partial"}
    if in_all["state"] in ("copy", "partial"):
        newest = [line[1] for line in all_lines if line[0] == "-"][-1]
        pid = patch_ids(repo, g("diff-tree", "-p", "--root", newest))
        in_all["patch_id"] = pid[0][0] if pid else ""
        in_all["branch_commit"] = newest
    pushed = "local-only"
    if origin_tip:
        if origin_tip == tip:
            pushed = "same"
        elif g("merge-base", "--is-ancestor", origin_tip, tip, check=False) is not None:
            pushed = "ahead"
        else:
            pushed = "diverged"
    return {
        "tip": tip,
        "base": base,
        "ahead": ahead,
        "behind": behind,
        "commits": commits,
        "trailers": trailers,
        "files": files,
        "landed": landed,
        "subject": g("log", "-1", "--format=%s", tip).strip(),
        "in_all": in_all,
        "pushed": pushed,
        "last_commit": g("log", "-1", "--format=%cI", tip).strip(),
    }


def picked_shas(repo, next_ref=NEXT):
    """(shas, subjects) from `(cherry picked from commit ...)` trailers on release/next.

    Subjects cover branches amended after their -x copy landed: the trailer then names a
    sha the branch no longer contains, but the copy keeps the commit subject.
    """
    log = git(repo, "log", "--format=%H%x00%B%x01", "--grep=cherry picked from commit", next_ref)
    shas, subjects = set(), set()
    for record in log.split("\x01"):
        _, _, body = record.strip().partition("\x00")
        shas.update(PICKED_RE.findall(body))
        if body.strip():
            subjects.add(body.strip().splitlines()[0])
    return shas, subjects


def copy_shas(repo):
    """Map patch-id -> sha of the commit on features/all (computed once, lazily)."""
    log = git(repo, "log", "-p", "--format=commit %H", f"{NEXT}..{ALL}")
    return {pid: sha for pid, sha in patch_ids(repo, log)}


def view_key(refs, worktree_text, drops):
    lines = [*refs, "--", *worktree_text.splitlines(), "--", *(f"build {d['drop']} {d['commit']}" for d in drops)]
    return hashlib.sha1("\n".join(sorted(lines)).encode()).hexdigest()[:8]


def load_cache(path):
    try:
        data = json.loads(Path(path).read_text())
    except (OSError, ValueError):
        return {}
    return data if data.get("schema") == SCHEMA else {}


def collect_facts(repo, local, origin, upstream_patterns, cache, use_cache):
    # origin/release/next is the truth for what landed; the local checkout may be behind
    next_ref = f"origin/{NEXT}" if NEXT in origin else NEXT
    next_tip, all_tip = origin.get(NEXT) or local.get(NEXT), local.get(ALL)
    names = sorted(set(local) | set(origin))
    facts = {}
    per_branch = cache.get("branches", {}) if use_cache else {}
    fresh = {}
    picked = None
    for name in names:
        if name in LONG_LIVED or SNAPSHOT_RE.match(name) or any(fnmatch.fnmatch(name, p) for p in upstream_patterns):
            continue
        tip = local.get(name) or origin[name]
        key = [tip, next_tip, all_tip, origin.get(name)]
        entry = per_branch.get(name)
        if entry and entry["key"] == key:
            facts[name] = entry["facts"]
        else:
            picked = picked if picked is not None else picked_shas(repo, next_ref)
            facts[name] = branch_facts(repo, name, tip, origin.get(name), next_ref, all_tip, picked)
        fresh[name] = {"key": key, "facts": facts[name]}
    return facts, fresh


def resolve_dependencies(facts):
    """Actual dependency: the deepest other unmerged branch whose tip is in this branch's commits.

    Declared dependencies are the trailers on commits this branch adds beyond that dependency.
    """
    by_tip = {}
    for name, f in facts.items():
        if f["ahead"] > 0:
            by_tip.setdefault(f["tip"], []).append(name)
    for name, f in facts.items():
        parents = [
            (len(facts[other]["commits"]), other)
            for tip in set(f["commits"]) & by_tip.keys()
            if tip != f["tip"]
            for other in by_tip[tip]
        ]
        f["depends_actual"] = max(parents)[1] if parents else None
        inherited = set(facts[f["depends_actual"]]["commits"]) | {facts[f["depends_actual"]]["tip"]} if parents else set()
        f["depends_on"] = list(dict.fromkeys(dep for sha, dep in f["trailers"] if sha not in inherited))


def overlaps(facts):
    """Pairs of unrelated branches whose own commits touch the same files."""
    pairs = {}
    names = sorted(n for n, f in facts.items() if f["ahead"] > 0 and not f["landed"])
    for i, a in enumerate(names):
        for b in names[i + 1:]:
            fa, fb = facts[a], facts[b]
            if fa["tip"] in set(fb["commits"]) or fb["tip"] in set(fa["commits"]):
                continue
            shared = sorted(
                f for f in set(fa["files"]) & set(fb["files"]) if not f.startswith(OVERLAP_IGNORED)
            )
            if shared:
                pairs[(a, b)] = shared
    return pairs


def build(repo, notes_path=None, drops=None, use_cache=True):
    repo = Path(repo).resolve()
    common = Path(git(repo, "rev-parse", "--path-format=absolute", "--git-common-dir").strip())
    cache_file = common / "ftree-cache.json"
    notes = load_notes(notes_path)
    local, origin, refs = list_refs(repo)
    worktree_text, worktrees = list_worktrees(repo)
    drop_list = read_drops(drops)
    key = view_key(refs, worktree_text, drop_list)
    cache = load_cache(cache_file) if use_cache else {}
    if cache.get("view_key") == key:
        facts, generated, pairs = cache["facts"], cache["generated"], cache["overlaps"]
        pairs = {tuple(k.split("\x00")): v for k, v in pairs.items()}
        fresh = None
    else:
        facts, fresh = collect_facts(repo, local, origin, notes["upstream"], cache, use_cache)
        resolve_dependencies(facts)
        pairs = overlaps(facts)
        generated = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
        copies = None
        for f in facts.values():
            if f["in_all"].get("patch_id"):
                copies = copies if copies is not None else copy_shas(repo)
                f["in_all"]["copy_of"] = copies.get(f["in_all"]["patch_id"], "")
        Path(cache_file).write_text(
            json.dumps(
                {
                    "schema": SCHEMA,
                    "view_key": key,
                    "generated": generated,
                    "facts": facts,
                    "overlaps": {"\x00".join(k): v for k, v in pairs.items()},
                    "branches": fresh,
                }
            )
        )
    return assemble(repo, notes, local, origin, facts, pairs, worktrees, drop_list, key, generated)


def assemble(repo, notes, local, origin, facts, pairs, worktrees, drop_list, key, generated):
    """Merge the git facts with notes, live worktree state and builds into the ftree.json shape."""
    dirty_by_branch = {}
    for tree in worktrees:
        out = git(tree["path"], "status", "--short", check=False)
        tree["dirty"] = bool(out and out.strip())
        if tree["branch"]:
            dirty_by_branch[tree["branch"]] = tree
    note_map = notes["branches"]
    warnings = []
    features = []
    for name, f in sorted(facts.items()):
        note = note_map.get(name, {})
        built = [
            {k: d[k] for k in ("drop", "where", "tests")}
            for d in drop_list
            if d["commit"] == f["tip"] or d["branch"] == name
        ]
        tree = dirty_by_branch.get(name)
        declared = f["depends_on"]
        actual = f["depends_actual"]
        merged = f["ahead"] == 0
        retire = bool(note.get("retire"))
        if merged:
            status = "merged"
        elif retire:
            status = "retired"
        elif f["landed"]:
            status = "landed (copy)"
        elif note.get("verified"):
            status = "verified"
        elif built:
            status = "built"
        elif f["pushed"] in ("same", "ahead"):
            status = "pushed"
        elif stale_age(f, tree):
            status = "stale"
        else:
            status = "todo"
        overlap = sorted({x for (a, b), files in pairs.items() if name in (a, b) for x in files})
        features.append(
            {
                "name": name,
                "tip": f["tip"],
                "base": {"ref": NEXT, "sha": f["base"], "computed": True},
                "ahead": f["ahead"],
                "behind": f["behind"],
                "pushed": f["pushed"],
                "local": name in local,
                "depends_on": declared,
                "depends_declared": bool(declared),
                "depends_actual": actual,
                "overlap_files": overlap,
                "in_all": f["in_all"],
                "merged_next": merged,
                "built": built,
                "worktree": {"path": tree["path"], "dirty": tree["dirty"]} if tree else None,
                "status": status,
                "note": note.get("note", ""),
                "desc": note.get("desc") or f["subject"],
                "after": note.get("depends", ""),
                "verified": note.get("verified", ""),
                "retire": retire,
                "last_commit": f["last_commit"],
                "group": note.get("group") or group_of(f, merged, retire, tree, declared, actual),
            }
        )
        warnings.extend(feature_warnings(features[-1], f, pairs, facts))
    for name in sorted(note_map):
        if name not in facts and name not in LONG_LIVED:
            warnings.append(
                {"branch": name, "code": "note-orphan", "severity": "info", "msg": "notes name a branch that no longer exists"}
            )
    for tree in worktrees:
        root = tree["branch"] in LONG_LIVED
        if tree["dirty"] and root:
            warnings.append({"branch": tree["branch"], "code": "dirty", "severity": "warn", "msg": f"dirty worktree {tree['path']}"})
    upstream_names = sorted(
        n
        for n in local.keys() | origin.keys()
        if any(fnmatch.fnmatch(n, p) for p in notes["upstream"]) and n not in LONG_LIVED
    )
    long_lived = {
        ref: ({"tip": local[ref], "built": [d["drop"] for d in drop_list if d["commit"] == local[ref]]} if ref in local else None)
        for ref in (NEXT, ALL, CURRENT)
    }
    remote = (git(repo, "remote", "get-url", "origin", check=False) or "").strip()
    return {
        "schema": SCHEMA,
        "repo": "/".join(re.split(r"[:/]", remote.removesuffix(".git"))[-2:]),
        "generated": generated,
        "hash": key,
        "tips": {n: t for n, t in sorted(local.items())},
        "origin_tips": {n: t for n, t in sorted(origin.items())},
        "planned_items": notes["planned"],
        "long_lived": long_lived,
        "main_alias": MAIN if local.get(MAIN) and local.get(MAIN) == local.get(NEXT) else None,
        "snapshots": sorted(n for n in local.keys() | origin.keys() if SNAPSHOT_RE.match(n)),
        "upstream_owned": upstream_names,
        "quarantine_tags": len((git(repo, "tag", "--list", "quarantine/*") or "").split()),
        "features": features,
        "warnings": warnings,
    }


def stale_age(f, tree):
    """True stale: unmerged, no copy in release/next or features/all, no live worktree, quiet for STALE_DAYS."""
    if tree or f["in_all"]["state"] != "absent":
        return False
    last = datetime.datetime.fromisoformat(f["last_commit"])
    return datetime.datetime.now(datetime.timezone.utc) - last > datetime.timedelta(days=STALE_DAYS)


def group_of(f, merged, retire, tree, declared, actual):
    if merged or retire:
        return "other"
    if f["landed"]:
        return "landed"
    state = f["in_all"]["state"]
    if state in ("copy", "ancestor"):
        return "in features/all"
    if declared or actual:
        return "dependent"
    if state == "partial":
        return "in features/all"
    if tree or f["pushed"] == "local-only":
        return "in-flight"
    return "solo"


def feature_warnings(feat, f, pairs, facts):
    name, out = feat["name"], []

    def warn(code, msg):
        out.append({"branch": name, "code": code, "severity": "warn", "msg": msg})

    done = feat["merged_next"] or feat["retire"]
    if not NAME_RE.match(name):
        warn("name-lint", "name does not match <type>/<kebab-words>")
    if feat["local"] and f["pushed"] == "local-only" and not done:
        warn("local-only", "not on origin")
    if feat["worktree"] and feat["worktree"]["dirty"]:
        warn("dirty", f"dirty worktree {feat['worktree']['path']}")
    if f["landed"] and not feat["retire"]:
        warn("landed-copy", "all own commits landed in release/next as copies; retire it in the notes")
    if f["depends_actual"] and not f["depends_on"] and not done:
        warn("not-self-contained", f"stacks on {f['depends_actual']} without a depends-on trailer")
    if not f["depends_on"] and not done:
        for (a, b), files in sorted(pairs.items()):
            other = b if a == name else a if b == name else None
            if other and not facts[other]["depends_on"] and name == a:
                warn("undeclared-dep", f"{a} and {b} both touch {', '.join(files[:3])}" + (" ..." if len(files) > 3 else ""))
    return out


def render(tree):
    """Return (ftree.md, ftree-slim.md): one indented tree rooted at release/next."""
    head = f"computed {tree['generated']} tips {tree['hash']}"
    shown = [f for f in tree["features"] if f["status"] != "merged"]
    merged = len(tree["features"]) - len(shown)
    names = {f["name"] for f in shown}
    children = {None: []}
    for feat in shown:
        parent = next((d for d in [feat["after"], *feat["depends_on"], feat["depends_actual"]] if d in names), None)
        children.setdefault(parent, []).append(feat)
    ll = tree["long_lived"]
    in_all = [f for f in shown if f["in_all"]["state"] in ("copy", "ancestor", "partial")]
    alias = f" (= {MAIN})" if tree["main_alias"] else ""

    def label(feat, with_desc):
        tag = feat["status"] + (", in all" if feat in in_all else "")
        return f"{feat['name']}  [{tag}]" + (f"  {feat['desc']}" if with_desc else "")

    def lines(with_desc):
        root = f"{NEXT}{alias}  [root]" + (f"  {ll[NEXT]['tip'][:8]}" if ll[NEXT] else "")
        tail = [
            f"{ALL}  [combined]" + (f"  {len(in_all)} of {len(shown)} open features" if with_desc else ""),
            f"{CURRENT}  [{'root' if ll[CURRENT] else 'not created'}]",
        ]
        if merged:
            tail.append(f"merged into {NEXT}: {merged} branches")
        out = [root]

        def walk(feats, prefix, last_group):
            for k, feat in enumerate(feats):
                last = last_group and k == len(feats) - 1
                out.append(f"{prefix}{'└─' if last else '├─'} {label(feat, with_desc)}")
                walk(children.get(feat["name"], []), prefix + ("   " if last else "│  "), True)

        top = children[None]
        walk(top, "", False)
        for k, text in enumerate(tail):
            out.append(f"{'└─' if k == len(tail) - 1 else '├─'} {text}")
        return out

    def extras(with_desc):
        out = []
        if tree["snapshots"]:
            out.append(f"snapshots: {', '.join(tree['snapshots'])}" if with_desc else f"snapshots: {len(tree['snapshots'])}")
        if tree["quarantine_tags"]:
            out.append(f"quarantine/*: {tree['quarantine_tags']} tags")
        if tree["upstream_owned"]:
            first = f" ({', '.join(tree['upstream_owned'][:3])} ...)" if with_desc else ""
            out.append(f"upstream-owned: {len(tree['upstream_owned'])} branches collapsed{first}")
        return out

    full = [head, *lines(True), *extras(True)]
    slim = [head, *lines(False), *extras(False)]
    return "\n".join(full) + "\n", "\n".join(slim) + "\n"


PLANNED = "release/planned"
ANSI = {"white": "\x1b[97m", "gray": "\x1b[38;5;250m", "green": "\x1b[92m"}
RESET = "\x1b[0m"


def render_planned(tree, items=None, cursor=(), color=False):
    """Tab-indented view: release/planned, release/next and release/current as sibling roots.

    One node per line, `name<TAB>[status]`, one tab per level. Unlanded branches and the
    planned items (ideas, fixes, architecture updates) sit under release/planned; landed
    branches under release/next, whose sha is the origin tip. Items are plain names (ideas)
    or {"name": ..., "kind": ...} tables; None takes them from the notes. With color:
    white = coming, gray (256-color 250) = landed, green = cursor lines.
    """
    feats = [f for f in tree["features"] if not f["retire"]]
    landed_names = {f["name"] for f in feats if f["merged_next"] or f["status"] == "landed (copy)"}
    coming = [f for f in feats if f["name"] not in landed_names]
    names = {f["name"] for f in coming}
    children = {None: []}
    for feat in coming:
        parent = next((d for d in [feat["after"], *feat["depends_on"], feat["depends_actual"]] if d in names), None)
        children.setdefault(parent, []).append(feat)
    rows = [(0, PLANNED, "incoming", "white")]

    def walk(feats, level):
        for feat in feats:
            rows.append((level, feat["name"], feat["status"], "white"))
            walk(children.get(feat["name"], []), level + 1)

    walk(children[None], 1)
    for item in tree.get("planned_items", []) if items is None else items:
        item = {"name": item} if isinstance(item, str) else item
        rows.append((1, item["name"], item.get("kind", "idea"), "white"))
    next_tip = tree.get("origin_tips", {}).get(NEXT) or (tree["long_lived"][NEXT] or {}).get("tip", "")
    rows.append((0, NEXT, next_tip[:8], "gray"))
    for feat in feats:
        if feat["name"] in landed_names:
            rows.append((1, feat["name"], feat["status"], "gray"))
    current = tree["long_lived"][CURRENT]
    rows.append((0, CURRENT, current["tip"][:8] if current else "not created", "gray" if current else "white"))
    cursor = set(cursor)
    lines = []
    for level, name, status, tone in rows:
        text = "\t" * level + f"{name}\t[{status}]"
        if color:
            text = f"{ANSI['green' if name in cursor else tone]}{text}{RESET}"
        lines.append(text)
    return "\n".join(lines) + "\n"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("repo", nargs="?", default=".")
    parser.add_argument("--notes", default=None, help="notes file (default <repo>/docs/ftree-notes.toml)")
    parser.add_argument("--out", default=None, help="output dir (default <repo>/tmp)")
    parser.add_argument("--drops", default="/mnt/data/releases/prime-agent")
    parser.add_argument("--check", action="store_true", help="exit nonzero on warnings")
    parser.add_argument("--json", action="store_true", help="print ftree.json to stdout")
    parser.add_argument("--no-cache", action="store_true")
    parser.add_argument("--planned", action="store_true", help="print the tab-indented planned tree")
    parser.add_argument("--cursor", action="append", default=[], metavar="NAME", help="highlight a node green (repeatable)")
    parser.add_argument("--color", nargs="?", const="auto", default="never", choices=("auto", "always", "never"), help="color the planned tree (auto: tty only)")
    args = parser.parse_args(argv)
    repo = Path(args.repo).resolve()
    notes = args.notes or str(repo / "docs" / "ftree-notes.toml")
    out_dir = Path(args.out or repo / "tmp")
    tree = build(repo, notes, args.drops, use_cache=not args.no_cache)
    out_dir.mkdir(parents=True, exist_ok=True)
    full, slim = render(tree)
    planned = render_planned(tree, cursor=args.cursor)
    (out_dir / "ftree.md").write_text(full)
    (out_dir / "ftree-slim.md").write_text(slim)
    (out_dir / "ftree-planned.md").write_text(planned)
    (out_dir / "ftree.json").write_text(json.dumps(tree, indent=2) + "\n")
    if args.planned and (args.color == "always" or (args.color == "auto" and sys.stdout.isatty())):
        planned = render_planned(tree, cursor=args.cursor, color=True)
    print(json.dumps(tree, indent=2) if args.json else planned if args.planned else full, end="")
    bad = [w for w in tree["warnings"] if w["severity"] == "warn"]
    for w in tree["warnings"]:
        print(f"{w['severity']}: [{w['code']}] {w['branch']}: {w['msg']}", file=sys.stderr)
    return 1 if args.check and bad else 0


if __name__ == "__main__":
    sys.exit(main())
