#!/usr/bin/env python3
"""ADR-0001 native-first vetting gate & structural override ratchet for OwO Pixel.

Enforces the five ceilings pinned in `scripts/override-ceiling.json`:
1. `max_engine_file_loc`: Max LOC of `crates/owo-pixeld/src/engine.rs` or any `crates/owo-pixeld/src/engine/*.rs`.
2. `max_engine_core_duplications`: Count of duplicated core helper definitions in `crates/owo-pixeld/src/`.
3. `max_silent_drop_sites`: Count of audited silent drop patterns in daemon and UI transport/RPC code.
4. `max_unrun_verify_scripts`: Count of `scripts/verify-pix-*.py` scripts not invoked by `.github/workflows/ci.yml`.
5. `max_ui_app_js_loc`: LOC ceiling on `ui/app.js`.
"""

from __future__ import annotations

import argparse
import json
import pathlib
import re
import sys

CORE_DUP_FN_RE = re.compile(
    r"^\s*(?:pub(?:\([^)]*\))?\s+)?fn\s+(magic_wand_mask|apply_bayer_dither|expand_mirror_coords)\s*\(",
    re.MULTILINE,
)

SILENT_DROP_PATTERNS: list[tuple[str, re.Pattern[str], str]] = [
    (
        "crates/owo-pixeld/src/control.rs",
        re.compile(r"Err\(TrySendError::Full\(_\)\)\s*\|\s*Err\(TrySendError::Disconnected\(_\)\)"),
        "collapsed silent Full|Disconnected drop in EventHub::publish",
    ),
    (
        "crates/owo-pixeld/src/control.rs",
        re.compile(r"let\s+_\s*=\s*state\.hub\.publish\("),
        "discarded EventHub::publish result",
    ),
    (
        "crates/owo-pixeld/src/mcp.rs",
        re.compile(r"serde_json::to_string\(&resp\)\.ok\(\)"),
        "swallowed JSON-RPC serialization error via .ok()",
    ),
    (
        "ui/stream.js",
        re.compile(r"catch\s*\(\s*_err\s*\)\s*\{"),
        "swallowed SSE JSON parse error",
    ),
    (
        "ui/stream.js",
        re.compile(r"\.catch\s*\(\s*\(\s*\)\s*=>\s*\{"),
        "swallowed SSE stream transport error",
    ),
    (
        "ui/app.js",
        re.compile(r"daemonRpcQueue\s*=\s*next\.catch\s*\(\s*\(\s*\)\s*=>\s*\{\s*\}\s*\)"),
        "swallowed daemon RPC queue rejection",
    ),
]


def validate_non_neg_int(config: dict, key: str, config_path: pathlib.Path) -> int | None:
    value = config.get(key)
    if isinstance(value, bool) or not isinstance(value, int) or value < 0:
        print(
            f"error: invalid `{key}` in {config_path} (expected non-negative int)",
            file=sys.stderr,
        )
        return None
    return value


def measure_engine_files(repo_root: pathlib.Path) -> list[tuple[str, int]]:
    src_dir = repo_root / "crates" / "owo-pixeld" / "src"
    candidates: list[pathlib.Path] = []
    single = src_dir / "engine.rs"
    if single.is_file():
        candidates.append(single)
    engine_dir = src_dir / "engine"
    if engine_dir.is_dir():
        candidates.extend(sorted(engine_dir.rglob("*.rs")))
    return [
        (p.relative_to(repo_root).as_posix(), len(p.read_text(encoding="utf-8").splitlines()))
        for p in candidates
    ]


def find_core_duplications(repo_root: pathlib.Path) -> list[tuple[str, int, str]]:
    src_dir = repo_root / "crates" / "owo-pixeld" / "src"
    hits: list[tuple[str, int, str]] = []
    for path in sorted(src_dir.rglob("*.rs")):
        text = path.read_text(encoding="utf-8")
        rel = path.relative_to(repo_root).as_posix()
        for match in CORE_DUP_FN_RE.finditer(text):
            line_no = text.count("\n", 0, match.start()) + 1
            hits.append((rel, line_no, match.group(1)))
    return hits


def find_silent_drops(repo_root: pathlib.Path) -> list[tuple[str, int, str]]:
    hits: list[tuple[str, int, str]] = []
    for rel, pattern, desc in SILENT_DROP_PATTERNS:
        full = repo_root / rel
        if not full.is_file():
            continue
        text = full.read_text(encoding="utf-8")
        for match in pattern.finditer(text):
            line_no = text.count("\n", 0, match.start()) + 1
            hits.append((rel, line_no, desc))
    return hits


def find_unrun_verify_scripts(repo_root: pathlib.Path) -> list[str]:
    scripts_dir = repo_root / "scripts"
    ci_path = repo_root / ".github" / "workflows" / "ci.yml"
    ci_text = ci_path.read_text(encoding="utf-8") if ci_path.is_file() else ""
    unrun: list[str] = []
    if scripts_dir.is_dir():
        for path in sorted(scripts_dir.glob("verify-pix-*.py")):
            rel = path.relative_to(repo_root).as_posix()
            if rel not in ci_text and path.name not in ci_text:
                unrun.append(rel)
    return unrun


def parse_args(argv: list[str]) -> argparse.Namespace:
    default_root = pathlib.Path(__file__).resolve().parent.parent
    parser = argparse.ArgumentParser(description="ADR-0001 structural override ratchet gate.")
    parser.add_argument(
        "--repo-root",
        type=pathlib.Path,
        default=default_root,
        help="Repository root directory.",
    )
    parser.add_argument(
        "--config",
        type=pathlib.Path,
        default=None,
        help="Path to override-ceiling.json (defaults to <repo-root>/scripts/override-ceiling.json).",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(sys.argv[1:] if argv is None else argv)
    repo_root = args.repo_root.resolve()
    config_path = (
        args.config.resolve()
        if args.config is not None
        else (repo_root / "scripts" / "override-ceiling.json")
    )

    try:
        config = json.loads(config_path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as err:
        print(f"error: failed to read {config_path}: {err}", file=sys.stderr)
        return 2

    if not isinstance(config, dict):
        print(f"error: {config_path} must contain a JSON object", file=sys.stderr)
        return 2

    max_engine_loc = validate_non_neg_int(config, "max_engine_file_loc", config_path)
    max_core_dups = validate_non_neg_int(config, "max_engine_core_duplications", config_path)
    max_silent_drops = validate_non_neg_int(config, "max_silent_drop_sites", config_path)
    max_unrun_scripts = validate_non_neg_int(config, "max_unrun_verify_scripts", config_path)
    max_ui_app_loc = validate_non_neg_int(config, "max_ui_app_js_loc", config_path)

    if any(
        v is None
        for v in (
            max_engine_loc,
            max_core_dups,
            max_silent_drops,
            max_unrun_scripts,
            max_ui_app_loc,
        )
    ):
        return 2

    assert max_engine_loc is not None
    assert max_core_dups is not None
    assert max_silent_drops is not None
    assert max_unrun_scripts is not None
    assert max_ui_app_loc is not None

    engine_files = measure_engine_files(repo_root)
    if not engine_files:
        print("error: no engine.rs or engine/*.rs found under crates/owo-pixeld/src", file=sys.stderr)
        return 2
    worst_engine_file, worst_engine_loc = max(engine_files, key=lambda item: item[1])

    core_dups = find_core_duplications(repo_root)
    silent_drops = find_silent_drops(repo_root)
    unrun_scripts = find_unrun_verify_scripts(repo_root)

    ui_app_path = repo_root / "ui" / "app.js"
    if not ui_app_path.is_file():
        print(f"error: missing {ui_app_path}", file=sys.stderr)
        return 2
    ui_app_loc = len(ui_app_path.read_text(encoding="utf-8").splitlines())

    errors: list[str] = []
    hints: list[str] = []

    if worst_engine_loc > max_engine_loc:
        errors.append(
            f"engine file LOC breach: {worst_engine_file} has {worst_engine_loc} lines, "
            f"exceeding max_engine_file_loc ({max_engine_loc})"
        )
    elif worst_engine_loc < max_engine_loc:
        hints.append(
            f"ratchet-down hint: lower max_engine_file_loc from {max_engine_loc} to {worst_engine_loc}"
        )

    if len(core_dups) > max_core_dups:
        errors.append(
            f"core duplication breach: {len(core_dups)} duplicated fn(s) exceed "
            f"max_engine_core_duplications ({max_core_dups})"
        )
        for rel, line_no, fn_name in core_dups:
            errors.append(f"  {rel}:{line_no}: fn {fn_name}")
    elif len(core_dups) < max_core_dups:
        hints.append(
            f"ratchet-down hint: lower max_engine_core_duplications from {max_core_dups} to {len(core_dups)}"
        )

    if len(silent_drops) > max_silent_drops:
        errors.append(
            f"silent drop breach: {len(silent_drops)} site(s) exceed "
            f"max_silent_drop_sites ({max_silent_drops})"
        )
        for rel, line_no, desc in silent_drops:
            errors.append(f"  {rel}:{line_no}: {desc}")
    elif len(silent_drops) < max_silent_drops:
        hints.append(
            f"ratchet-down hint: lower max_silent_drop_sites from {max_silent_drops} to {len(silent_drops)}"
        )

    if len(unrun_scripts) > max_unrun_scripts:
        errors.append(
            f"unrun verify script breach: {len(unrun_scripts)} script(s) exceed "
            f"max_unrun_verify_scripts ({max_unrun_scripts})"
        )
    elif len(unrun_scripts) < max_unrun_scripts:
        hints.append(
            f"ratchet-down hint: lower max_unrun_verify_scripts from {max_unrun_scripts} to {len(unrun_scripts)}"
        )

    if ui_app_loc > max_ui_app_loc:
        errors.append(
            f"ui/app.js LOC breach: ui/app.js has {ui_app_loc} lines, "
            f"exceeding max_ui_app_js_loc ({max_ui_app_loc})"
        )
    elif ui_app_loc < max_ui_app_loc:
        hints.append(
            f"ratchet-down hint: lower max_ui_app_js_loc from {max_ui_app_loc} to {ui_app_loc}"
        )

    if errors:
        print("override-ratchet failed (ADR-0001):", file=sys.stderr)
        for err in errors:
            print(f"  - {err}", file=sys.stderr)
        return 1

    print(
        f"override-ratchet ok: engine_max_loc={worst_engine_loc}/{max_engine_loc} [{worst_engine_file}], "
        f"core_dups={len(core_dups)}/{max_core_dups}, "
        f"silent_drops={len(silent_drops)}/{max_silent_drops}, "
        f"unrun_verify={len(unrun_scripts)}/{max_unrun_scripts}, "
        f"ui_app_loc={ui_app_loc}/{max_ui_app_loc}"
    )
    for hint in hints:
        print(f"  {hint}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
