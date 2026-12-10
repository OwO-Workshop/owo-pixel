#!/usr/bin/env python3
"""4-Tier verification suite (RULE-030) for PIX-01:
- Tier 1 (Unit): Cargo workspace fmt/check/clippy/test (--locked) + compile-time float_arithmetic denial in core & procgen.
- Tier 2 (Integration): .owo-spec/ sync integrity, bash -n scripts/sync-spec.sh, governance files, and share/owo/components/pixel.json schema validation.
- Tier 3 (Sim): Cross-target wasm32-unknown-unknown build (--locked) for owo-pixel-core & owo-pixel-procgen + native workspace check.
- Tier 4 (Agent Fuzzing): UI strict-CSP hygiene check + fail-closed fuzzing of malformed pixel.json & ui/ violations.
"""

from __future__ import annotations

import argparse
import copy
import json
import os
import re
import subprocess
import time
from pathlib import Path
from typing import Any


REQUIRED_GOVERNANCE_FILES = (
    "AGENTS.md",
    "LICENSE",
    "CONTRIBUTING.md",
    "SECURITY.md",
    "TRADEMARK.md",
    "README.md",
)

REQUIRED_SPEC_FILES = (
    ".owo-spec/SPEC_VERSION",
    ".owo-spec/CHARTER.md",
    ".owo-spec/products/owo-pixel.md",
    ".owo-spec/schemas/v1/component-manifest.schema.json",
    ".owo-spec/schemas/v1/pixel.schema.json",
)

REQUIRED_UI_FILES = (
    "ui/index.html",
    "ui/app.js",
    "ui/styles.css",
)

CSP_FORBIDDEN_PATTERNS: tuple[tuple[str, re.Pattern[str]], ...] = (
    ("external_http_url", re.compile(r"(?:https?|wss?)://", re.IGNORECASE)),
    (
        "protocol_relative_url",
        re.compile(r"""(?:(?:src|href)\s*=\s*['"]//|url\(\s*['"]?//|fetch\(\s*['"]//)""", re.IGNORECASE),
    ),
    ("javascript_url", re.compile(r"\bjavascript:", re.IGNORECASE)),
    ("wasm_api", re.compile(r"\bWebAssembly\b")),
    ("wasm_extension", re.compile(r"\.wasm\b", re.IGNORECASE)),
    ("wasm_unsafe_eval", re.compile(r"wasm-unsafe-eval", re.IGNORECASE)),
    ("unsafe_eval", re.compile(r"unsafe-eval", re.IGNORECASE)),
    ("unsafe_inline", re.compile(r"unsafe-inline", re.IGNORECASE)),
    ("eval_call", re.compile(r"\beval\s*\(")),
    ("new_function", re.compile(r"\bnew\s+Function\s*\(")),
)

HTML_INLINE_PATTERNS: tuple[tuple[str, re.Pattern[str]], ...] = (
    ("inline_script", re.compile(r"<script(?![^>]*\ssrc=)[^>]*>", re.IGNORECASE)),
    ("inline_script", re.compile(r"<script[^>]*\ssrc=[^>]*>(?!\s*</script\s*>)", re.IGNORECASE)),
    ("inline_style_tag", re.compile(r"<style\b", re.IGNORECASE)),
    ("inline_event_handler", re.compile(r"\son[a-z]+\s*=", re.IGNORECASE)),
    ("inline_style_attr", re.compile(r"\sstyle\s*=", re.IGNORECASE)),
)

META_CSP_RE = re.compile(
    r"""<meta\s+[^>]*http-equiv\s*=\s*(?:"Content-Security-Policy"|'Content-Security-Policy')[^>]*content\s*=\s*(?:"([^"]+)"|'([^']+)')""",
    re.IGNORECASE,
)

FLOAT_DENY_RE = re.compile(r"(?m)^\s*#!\s*\[\s*(?:deny|forbid)\s*\([^)]*clippy::float_arithmetic")
NO_STD_RE = re.compile(r"(?m)^\s*#!\s*\[\s*no_std\s*\]")


def _resolve_ref(root_schema: dict[str, Any], ref: str) -> dict[str, Any]:
    if not ref.startswith("#/"):
        raise ValueError(f"unsupported $ref: {ref}")
    node: Any = root_schema
    for part in ref[2:].split("/"):
        if not isinstance(node, dict) or part not in node:
            raise ValueError(f"unresolved $ref: {ref}")
        node = node[part]
    if not isinstance(node, dict):
        raise ValueError(f"$ref target is not an object: {ref}")
    return node


def _check_type(expected: str, value: Any) -> bool:
    if expected == "object":
        return isinstance(value, dict)
    if expected == "array":
        return isinstance(value, list)
    if expected == "string":
        return isinstance(value, str)
    if expected == "boolean":
        return isinstance(value, bool)
    if expected == "integer":
        return isinstance(value, int) and not isinstance(value, bool)
    if expected == "number":
        return isinstance(value, (int, float)) and not isinstance(value, bool)
    if expected == "null":
        return value is None
    return False


def _compile_ecma_pattern(pattern: str) -> str:
    if pattern.endswith("$") and not pattern.endswith(r"\$"):
        return pattern[:-1] + r"\Z"
    return pattern


def validate_against_schema(
    instance: Any,
    schema: dict[str, Any],
    root_schema: dict[str, Any] | None = None,
    path: str = "$",
) -> list[dict[str, str]]:
    """Minimal Draft 2020-12 JSON Schema validator (stdlib-only) returning structured errors."""
    if root_schema is None:
        root_schema = schema
    errors: list[dict[str, str]] = []

    if "$ref" in schema:
        resolved = _resolve_ref(root_schema, schema["$ref"])
        merged = {k: v for k, v in schema.items() if k != "$ref"}
        errors.extend(validate_against_schema(instance, resolved, root_schema, path))
        if merged:
            errors.extend(validate_against_schema(instance, merged, root_schema, path))
        return errors

    if "not" in schema and isinstance(schema["not"], dict):
        if not validate_against_schema(instance, schema["not"], root_schema, path):
            errors.append(
                {
                    "code": "forbidden_not_match",
                    "field": path,
                    "message": f"value {instance!r} matched forbidden 'not' subschema",
                }
            )

    if "const" in schema:
        expected_const = schema["const"]
        if type(instance) is not type(expected_const) or instance != expected_const:
            errors.append(
                {
                    "code": "const_mismatch",
                    "field": path,
                    "message": f"expected constant {expected_const!r}, got {instance!r}",
                }
            )

    if "enum" in schema:
        if not any(type(instance) is type(v) and instance == v for v in schema["enum"]):
            errors.append(
                {
                    "code": "enum_mismatch",
                    "field": path,
                    "message": f"value {instance!r} not in allowed enum {schema['enum']!r}",
                }
            )

    if "type" in schema:
        expected_type = schema["type"]
        if not _check_type(expected_type, instance):
            errors.append(
                {
                    "code": "type_mismatch",
                    "field": path,
                    "message": f"expected type {expected_type}, got {type(instance).__name__}",
                }
            )
            return errors

    if isinstance(instance, str):
        if "\x00" in instance:
            errors.append(
                {"code": "nul_byte", "field": path, "message": "string must not contain NUL bytes"}
            )
        if "minLength" in schema and len(instance) < schema["minLength"]:
            errors.append(
                {
                    "code": "min_length",
                    "field": path,
                    "message": f"length {len(instance)} < minLength {schema['minLength']}",
                }
            )
        if "maxLength" in schema and len(instance) > schema["maxLength"]:
            errors.append(
                {
                    "code": "max_length",
                    "field": path,
                    "message": f"length {len(instance)} > maxLength {schema['maxLength']}",
                }
            )
        if "pattern" in schema and re.search(_compile_ecma_pattern(schema["pattern"]), instance) is None:
            errors.append(
                {
                    "code": "pattern_mismatch",
                    "field": path,
                    "message": f"value {instance!r} does not match pattern {schema['pattern']!r}",
                }
            )

    if isinstance(instance, list):
        if "maxItems" in schema and len(instance) > schema["maxItems"]:
            errors.append(
                {
                    "code": "max_items",
                    "field": path,
                    "message": f"length {len(instance)} > maxItems {schema['maxItems']}",
                }
            )
        if schema.get("uniqueItems"):
            seen: list[Any] = []
            for item in instance:
                if any(type(item) is type(prev) and item == prev for prev in seen):
                    errors.append(
                        {"code": "duplicate_item", "field": path, "message": f"duplicate item {item!r}"}
                    )
                    break
                seen.append(item)
        if "items" in schema and isinstance(schema["items"], dict):
            for idx, item in enumerate(instance):
                errors.extend(
                    validate_against_schema(item, schema["items"], root_schema, f"{path}[{idx}]")
                )

    if isinstance(instance, dict):
        for req in schema.get("required", []):
            if req not in instance:
                errors.append(
                    {
                        "code": "missing_required",
                        "field": f"{path}.{req}",
                        "message": f"missing required property {req!r}",
                    }
                )
        props = schema.get("properties", {})
        if schema.get("additionalProperties") is False:
            for key in sorted(instance.keys()):
                if key not in props:
                    errors.append(
                        {
                            "code": "additional_property",
                            "field": f"{path}.{key}",
                            "message": f"unknown property {key!r} is disallowed",
                        }
                    )
        for key, prop_schema in props.items():
            if key in instance:
                errors.extend(
                    validate_against_schema(instance[key], prop_schema, root_schema, f"{path}.{key}")
                )

    return errors


def validate_pixel_manifest(data: Any, schema: dict[str, Any]) -> list[dict[str, str]]:
    """Validate pixel.json against component-manifest.schema.json + OwO Pixel invariants."""
    errors = validate_against_schema(data, schema)
    if isinstance(data, dict):
        sock = data.get("direct_socket")
        if isinstance(sock, str) and len(sock.encode("utf-8")) > 103:
            errors.append(
                {
                    "code": "sun_len_exceeded",
                    "field": "$.direct_socket",
                    "message": f"direct_socket UTF-8 length {len(sock.encode('utf-8'))} > 103",
                }
            )
        # Omitted csp_opt_in defaults to [] per schema; explicit non-empty opt-ins are forbidden.
        if data.get("csp_opt_in", []) != []:
            errors.append(
                {
                    "code": "csp_opt_in_forbidden",
                    "field": "$.csp_opt_in",
                    "message": f"OwO Pixel must preserve strict CSP (csp_opt_in: []), got {data.get('csp_opt_in')!r}",
                }
            )
        # Omitted supports_mux_metal_stage defaults to false per schema.
        if data.get("supports_mux_metal_stage", False) is not False:
            errors.append(
                {
                    "code": "metal_stage_mismatch",
                    "field": "$.supports_mux_metal_stage",
                    "message": "OwO Pixel uses Zero-WASM Canvas2D (supports_mux_metal_stage must be false)",
                }
            )
    return errors


def _has_strict_script_src_csp(html_text: str) -> bool:
    stripped = re.sub(r"<!--.*?-->", "", html_text, flags=re.DOTALL)
    for match in META_CSP_RE.finditer(stripped):
        policy = match.group(1) or match.group(2) or ""
        directives = [d.strip() for d in policy.split(";") if d.strip()]
        for directive in directives:
            tokens = directive.split()
            if tokens and tokens[0].lower() == "script-src":
                return tokens[1:] == ["'self'"]
    return False


ALLOWED_XML_NS_RE = re.compile(
    r"""(?<=['"])http://www\.w3\.org/(?:2000/svg|1999/xlink)(?=['"])""",
)

REQUIRED_TOKEN_CSS_VARS: tuple[str, ...] = (
    "--owo-space-1",
    "--owo-space-2",
    "--owo-space-3",
    "--owo-space-4",
    "--owo-space-5",
    "--owo-space-6",
    "--owo-space-8",
    "--owo-radius-sm",
    "--owo-radius-md",
    "--owo-radius-lg",
    "--owo-radius-pill",
    "--owo-font-display",
    "--owo-font-mono",
    "--owo-font-sans",
)


def check_css_tokens(rel_path: str, css_text: str) -> list[dict[str, str]]:
    """Verify CSS block comments are balanced and :root exposes required design tokens."""
    violations: list[dict[str, str]] = []
    idx = 0
    n = len(css_text)
    stripped_parts: list[str] = []
    while idx < n:
        start = css_text.find("/*", idx)
        if start == -1:
            stripped_parts.append(css_text[idx:])
            break
        stripped_parts.append(css_text[idx:start])
        end = css_text.find("*/", start + 2)
        if end == -1:
            violations.append(
                {
                    "code": "unclosed_css_comment",
                    "file": rel_path,
                    "message": f"unclosed CSS block comment at offset {start}",
                }
            )
            break
        if "/*" in css_text[start + 2 : end]:
            violations.append(
                {
                    "code": "swallowed_css_comment",
                    "file": rel_path,
                    "message": f"unclosed CSS comment swallowed subsequent '/*' before offset {end}",
                }
            )
        idx = end + 2

    stripped = "".join(stripped_parts)
    root_match = re.search(r":root\s*\{([^}]*)\}", stripped, flags=re.DOTALL)
    if not root_match:
        violations.append(
            {
                "code": "missing_root_tokens",
                "file": rel_path,
                "message": "missing top-level :root { ... } block in tokens.css",
            }
        )
        return violations

    found = set(re.findall(r"(--owo-[a-z0-9-]+)\s*:", root_match.group(1)))
    missing = [tok for tok in REQUIRED_TOKEN_CSS_VARS if tok not in found]
    if missing:
        violations.append(
            {
                "code": "missing_root_tokens",
                "file": rel_path,
                "message": f"missing required :root tokens: {', '.join(missing)}",
            }
        )
    return violations


ALLOWED_UI_WOFF2_FILES = frozenset(
    {
        "ui-kit/fonts/sub-SpaceGrotesk-700.woff2",
        "ui-kit/fonts/sub-JetBrainsMono-400.woff2",
    }
)
ALLOWED_UI_OFL_FILES = frozenset(
    {
        "ui-kit/fonts/OFL-SpaceGrotesk.txt",
        "ui-kit/fonts/OFL-JetBrainsMono.txt",
    }
)
ALLOWED_COMMENT_URLS_RE = re.compile(
    r"https?://(?:scripts\.sil\.org/OFL|constdecimalserrno\.dev/?|github\.com/JetBrains/JetBrainsMono|github\.com/floriankarsten/space-grotesk)",
    re.IGNORECASE,
)


def check_ui_content(rel_path: str, content: str) -> list[dict[str, str]]:
    """Check a single UI file for strict-CSP, zero-WASM, zero-CDN hygiene."""
    violations: list[dict[str, str]] = []
    url_scan_content = ALLOWED_XML_NS_RE.sub("", content)
    norm_rel = rel_path.replace("\\", "/")
    if norm_rel.endswith("tokens/tokens.css") or norm_rel.endswith(tuple(ALLOWED_UI_OFL_FILES)):
        url_scan_content = ALLOWED_COMMENT_URLS_RE.sub("", url_scan_content)
    for code, pat in CSP_FORBIDDEN_PATTERNS:
        target = url_scan_content if code == "external_http_url" else content
        if pat.search(target):
            violations.append(
                {"code": code, "file": rel_path, "message": f"forbidden pattern {code} found"}
            )
    if rel_path.lower().endswith(".html"):
        for code, pat in HTML_INLINE_PATTERNS:
            if pat.search(content):
                violations.append(
                    {"code": code, "file": rel_path, "message": f"forbidden inline HTML pattern {code}"}
                )
        if not _has_strict_script_src_csp(content):
            violations.append(
                {
                    "code": "missing_strict_csp",
                    "file": rel_path,
                    "message": "HTML must declare <meta http-equiv=\"Content-Security-Policy\"> with exact script-src 'self'",
                }
            )
    return violations


def check_ui_tree(ui_root: Path) -> list[dict[str, str]]:
    if ui_root.is_symlink():
        return [{"code": "symlink_forbidden", "file": str(ui_root), "message": "ui/ root must not be a symlink"}]
    if not ui_root.is_dir():
        return [{"code": "missing_ui_dir", "file": str(ui_root), "message": "ui/ directory missing"}]
    violations: list[dict[str, str]] = []
    woff2_total_bytes = 0
    for path in sorted(ui_root.rglob("*")):
        if path.is_symlink():
            violations.append(
                {"code": "symlink_forbidden", "file": str(path), "message": "symlinks forbidden in ui/"}
            )
            continue
        if not path.is_file():
            continue
        rel = path.relative_to(ui_root.parent).as_posix()
        rel_in_ui = path.relative_to(ui_root).as_posix()
        if rel_in_ui in ALLOWED_UI_WOFF2_FILES:
            raw = path.read_bytes()
            declared_len = int.from_bytes(raw[8:12], "big") if len(raw) >= 12 else -1
            if not raw.startswith(b"wOF2") or declared_len != len(raw):
                violations.append(
                    {"code": "invalid_woff2_font", "file": rel, "message": "font under ui-kit/fonts/ failed wOF2 header/length validation"}
                )
            woff2_total_bytes += len(raw)
            continue
        try:
            text = path.read_text(encoding="utf-8")
        except UnicodeDecodeError:
            violations.append(
                {"code": "binary_in_ui_scaffold", "file": rel, "message": "unexpected binary file in ui/"}
            )
            continue
        violations.extend(check_ui_content(rel, text))
    if woff2_total_bytes > 30720:
        violations.append(
            {
                "code": "woff2_budget_exceeded",
                "file": "ui/ui-kit/fonts/",
                "message": f"self-hosted woff2 fonts total {woff2_total_bytes} bytes (> 30720 B budget)",
            }
        )
    return violations


def _cargo_env() -> dict[str, str]:
    env = os.environ.copy()
    home = env.get("HOME", "")
    cargo_bin = os.path.join(home, ".cargo", "bin")
    if home and os.path.isdir(cargo_bin):
        env["PATH"] = f"{cargo_bin}:{env.get('PATH', '')}"
    return env


def _run(cmd: list[str], cwd: Path) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        cmd,
        cwd=str(cwd),
        env=_cargo_env(),
        capture_output=True,
        text=True,
        check=False,
    )


def run_tier1_unit(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    checks: list[dict[str, Any]] = []

    for label, cmd in (
        (
            "cargo_fmt",
            [
                "cargo",
                "fmt",
                "-p",
                "owo-pixel-core",
                "-p",
                "owo-pixel-procgen",
                "-p",
                "owo-pixel-io",
                "-p",
                "owo-pixeld",
                "--",
                "--check",
            ],
        ),
        ("cargo_check", ["cargo", "check", "--locked", "--workspace", "--all-targets"]),
        ("cargo_clippy", ["cargo", "clippy", "--locked", "--workspace", "--all-targets", "--", "-D", "warnings"]),
        ("cargo_test", ["cargo", "test", "--locked", "--workspace"]),
    ):
        proc = _run(cmd, repo_root)
        checks.append(
            {
                "name": label,
                "ok": proc.returncode == 0,
                "rc": proc.returncode,
                "stderr_tail": proc.stderr.strip().splitlines()[-10:],
            }
        )

    for crate in ("owo-pixel-core", "owo-pixel-procgen"):
        lib_rs = repo_root / "crates" / crate / "src" / "lib.rs"
        clippy_toml = repo_root / "crates" / crate / "clippy.toml"
        lib_text = lib_rs.read_text(encoding="utf-8") if lib_rs.is_file() else ""
        clippy_text = clippy_toml.read_text(encoding="utf-8") if clippy_toml.is_file() else ""
        has_deny = bool(FLOAT_DENY_RE.search(lib_text)) and bool(NO_STD_RE.search(lib_text))
        has_clippy_ban = '"f32"' in clippy_text and '"f64"' in clippy_text
        checks.append(
            {
                "name": f"float_gate_{crate}",
                "ok": has_deny and has_clippy_ban,
                "detail": f"lib_rs_no_std_and_deny={has_deny}, clippy_toml_f32_f64={has_clippy_ban}",
            }
        )

    ok = all(c["ok"] for c in checks)
    return {"tier": 1, "ok": ok, "elapsed_s": round(time.monotonic() - t0, 3), "checks": checks}


def run_tier2_integration(repo_root: Path, spec_dir: str | None) -> dict[str, Any]:
    t0 = time.monotonic()
    errors: list[dict[str, str]] = []

    for rel in REQUIRED_GOVERNANCE_FILES:
        if not (repo_root / rel).is_file():
            errors.append({"code": "missing_governance", "field": rel, "message": f"missing {rel}"})

    agents_path = repo_root / "AGENTS.md"
    if agents_path.is_file():
        agents_text = agents_path.read_text(encoding="utf-8")
        if "## Ticket runbook" not in agents_text:
            errors.append(
                {
                    "code": "missing_runbook_settings",
                    "field": "AGENTS.md",
                    "message": "AGENTS.md missing '## Ticket runbook' section",
                }
            )

    for rel in REQUIRED_SPEC_FILES:
        if not (repo_root / rel).is_file():
            errors.append({"code": "missing_spec_file", "field": rel, "message": f"missing {rel}"})

    manifest_path = repo_root / "share/owo/components/pixel.json"
    schema_path = repo_root / ".owo-spec/schemas/v1/component-manifest.schema.json"
    if not manifest_path.is_file():
        errors.append(
            {"code": "missing_manifest", "field": str(manifest_path), "message": "pixel.json missing"}
        )
    elif schema_path.is_file():
        try:
            schema = json.loads(schema_path.read_text(encoding="utf-8"))
            manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
            errors.extend(validate_pixel_manifest(manifest, schema))
        except (OSError, json.JSONDecodeError, ValueError) as exc:
            errors.append({"code": "json_error", "field": "pixel.json", "message": str(exc)})

    sync_script = repo_root / "scripts/sync-spec.sh"
    if not sync_script.is_file():
        errors.append(
            {"code": "missing_sync_script", "field": "scripts/sync-spec.sh", "message": "missing sync-spec.sh"}
        )
    else:
        syntax = _run(["bash", "-n", str(sync_script)], repo_root)
        if syntax.returncode != 0:
            errors.append(
                {
                    "code": "sync_script_syntax",
                    "field": "scripts/sync-spec.sh",
                    "message": syntax.stderr.strip() or "bash -n failed",
                }
            )

    resolved_spec = spec_dir or os.environ.get("OWO_SPEC_DIR")
    if not resolved_spec:
        sibling = repo_root.parent / "owo-spec"
        if (sibling / "scripts/sync-spec.sh").is_file():
            resolved_spec = str(sibling)

    sync_checked = False
    if resolved_spec and sync_script.is_file():
        proc = _run(["bash", str(sync_script), "--spec-dir", resolved_spec, "--check"], repo_root)
        sync_checked = True
        if proc.returncode != 0:
            errors.append(
                {
                    "code": "spec_drift",
                    "field": ".owo-spec/",
                    "message": proc.stderr.strip() or proc.stdout.strip() or "sync-spec --check failed",
                }
            )

    return {
        "tier": 2,
        "ok": len(errors) == 0,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "spec_drift_checked": sync_checked,
        "errors": errors,
    }


def run_tier3_sim(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    checks: list[dict[str, Any]] = []
    for label, cmd in (
        (
            "wasm32_core_procgen",
            [
                "cargo",
                "check",
                "--locked",
                "--target",
                "wasm32-unknown-unknown",
                "-p",
                "owo-pixel-core",
                "-p",
                "owo-pixel-procgen",
            ],
        ),
        ("native_workspace", ["cargo", "check", "--locked", "--workspace"]),
    ):
        proc = _run(cmd, repo_root)
        checks.append(
            {
                "name": label,
                "ok": proc.returncode == 0,
                "rc": proc.returncode,
                "stderr_tail": proc.stderr.strip().splitlines()[-10:],
            }
        )
    return {
        "tier": 3,
        "ok": all(c["ok"] for c in checks),
        "elapsed_s": round(time.monotonic() - t0, 3),
        "checks": checks,
    }


def run_tier4_fuzz(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    errors: list[dict[str, str]] = []

    for rel in REQUIRED_UI_FILES:
        if not (repo_root / rel).is_file():
            errors.append({"code": "missing_ui_file", "field": rel, "message": f"missing {rel}"})

    errors.extend(check_ui_tree(repo_root / "ui"))

    tokens_css = repo_root / "ui/tokens/tokens.css"
    if tokens_css.is_file():
        errors.extend(check_css_tokens("ui/tokens/tokens.css", tokens_css.read_text(encoding="utf-8")))

    schema_path = repo_root / ".owo-spec/schemas/v1/component-manifest.schema.json"
    manifest_path = repo_root / "share/owo/components/pixel.json"
    fuzz_passed = 0
    fuzz_total = 0

    if not schema_path.is_file() or not manifest_path.is_file():
        errors.append(
            {
                "code": "missing_fuzz_inputs",
                "field": "pixel.json",
                "message": "schema or manifest missing for Tier 4 fuzzing",
            }
        )
    else:
        try:
            schema = json.loads(schema_path.read_text(encoding="utf-8"))
            base = json.loads(manifest_path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError) as exc:
            errors.append({"code": "fuzz_load_error", "field": "pixel.json", "message": str(exc)})
        else:
            bad_manifests: list[tuple[str, str, dict[str, Any]]] = []

            m1 = copy.deepcopy(base)
            m1["csp_opt_in"] = ["wasm-unsafe-eval"]
            bad_manifests.append(("wasm_csp_opt_in", "csp_opt_in_forbidden", m1))

            m2 = copy.deepcopy(base)
            m2["supports_mux_metal_stage"] = True
            bad_manifests.append(("metal_stage_true", "metal_stage_mismatch", m2))

            m3 = copy.deepcopy(base)
            m3["binary_path"] = "../escape/owo-pixeld"
            bad_manifests.append(("path_traversal", "forbidden_not_match", m3))

            m4 = copy.deepcopy(base)
            m4["unknown_field"] = "bad"
            bad_manifests.append(("additional_property", "additional_property", m4))

            m5 = copy.deepcopy(base)
            m5["direct_socket"] = "/" + ("a" * 105)
            bad_manifests.append(("sun_len_overflow", "sun_len_exceeded", m5))

            for name, expected_code, candidate in bad_manifests:
                fuzz_total += 1
                errs = validate_pixel_manifest(candidate, schema)
                codes = {e["code"] for e in errs}
                if expected_code in codes:
                    fuzz_passed += 1
                else:
                    errors.append(
                        {
                            "code": "fuzz_manifest_missed",
                            "field": name,
                            "message": f"expected {expected_code}, got {sorted(codes)}",
                        }
                    )

    strict_meta = '<meta http-equiv="Content-Security-Policy" content="default-src \'self\'; script-src \'self\'">'
    bad_ui_samples: list[tuple[str, str, str, str]] = [
        ("cdn_font", "external_http_url", "ui/index.html", f'{strict_meta}<link href="https://fonts.googleapis.com/css">'),
        ("css_proto_rel", "protocol_relative_url", "ui/styles.css", "body { background: url(//cdn.example/x.png); }"),
        ("wasm_load", "wasm_api", "ui/app.js", "WebAssembly.instantiateStreaming(fetch('core.wasm'));"),
        ("inline_script", "inline_script", "ui/index.html", f"{strict_meta}<script>alert(1)</script>"),
        ("data_src_bypass", "inline_script", "ui/index.html", f'{strict_meta}<script data-src="./a.js">alert(1)</script>'),
        ("inline_handler", "inline_event_handler", "ui/index.html", f'{strict_meta}<button onclick="go()">x</button>'),
        ("unsafe_eval_csp", "wasm_unsafe_eval", "ui/index.html", '<meta http-equiv="Content-Security-Policy" content="script-src \'self\' \'wasm-unsafe-eval\'">'),
        ("wildcard_csp", "missing_strict_csp", "ui/index.html", '<meta http-equiv="Content-Security-Policy" content="script-src \'self\' *">'),
    ]
    for name, expected_code, rel, payload in bad_ui_samples:
        fuzz_total += 1
        codes = {v["code"] for v in check_ui_content(rel, payload)}
        if expected_code in codes:
            fuzz_passed += 1
        else:
            errors.append(
                {
                    "code": "fuzz_ui_missed",
                    "field": name,
                    "message": f"expected {expected_code}, got {sorted(codes)}",
                }
            )

    # Fuzz tokens.css unclosed comment swallowing :root
    fuzz_total += 1
    broken_tokens = "/* unclosed header\n:root {\n/* Surfaces */\n--owo-space-2: 8px;\n}\n"
    broken_codes = {v["code"] for v in check_css_tokens("ui/tokens/tokens.css", broken_tokens)}
    if "swallowed_css_comment" in broken_codes and "missing_root_tokens" in broken_codes:
        fuzz_passed += 1
    else:
        errors.append(
            {
                "code": "fuzz_tokens_missed",
                "field": "unclosed_tokens_comment",
                "message": f"expected swallowed_css_comment + missing_root_tokens, got {sorted(broken_codes)}",
            }
        )

    return {
        "tier": 4,
        "ok": len(errors) == 0,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "fuzz_cases": f"{fuzz_passed}/{fuzz_total}",
        "errors": errors,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="PIX-01 4-Tier verification suite")
    parser.add_argument("--tier", choices=("1", "2", "3", "4", "all"), default="all")
    parser.add_argument("--repo-root", default=None)
    parser.add_argument("--spec-dir", default=None)
    parser.add_argument("--check-ui-dir", default=None, help="Validate an arbitrary UI dir (fail-closed test)")
    parser.add_argument("--check-manifest", default=None, help="Validate an arbitrary manifest JSON file")
    args = parser.parse_args(argv)

    repo_root = Path(args.repo_root).resolve() if args.repo_root else Path(__file__).resolve().parent.parent

    if args.check_ui_dir:
        violations = check_ui_tree(Path(args.check_ui_dir))
        print(json.dumps({"ok": len(violations) == 0, "violations": violations}, indent=2))
        return 0 if not violations else 1

    if args.check_manifest:
        schema_path = repo_root / ".owo-spec/schemas/v1/component-manifest.schema.json"
        try:
            schema = json.loads(schema_path.read_text(encoding="utf-8"))
            manifest = json.loads(Path(args.check_manifest).read_text(encoding="utf-8"))
            errs = validate_pixel_manifest(manifest, schema)
        except (OSError, json.JSONDecodeError, ValueError) as exc:
            errs = [{"code": "manifest_load_error", "field": "$", "message": str(exc)}]
        print(json.dumps({"ok": len(errs) == 0, "errors": errs}, indent=2))
        return 0 if not errs else 1

    results: list[dict[str, Any]] = []
    tiers = ("1", "2", "3", "4") if args.tier == "all" else (args.tier,)
    for t in tiers:
        if t == "1":
            results.append(run_tier1_unit(repo_root))
        elif t == "2":
            results.append(run_tier2_integration(repo_root, args.spec_dir))
        elif t == "3":
            results.append(run_tier3_sim(repo_root))
        elif t == "4":
            results.append(run_tier4_fuzz(repo_root))

    overall_ok = all(r["ok"] for r in results)
    print(json.dumps({"ok": overall_ok, "results": results}, indent=2))
    return 0 if overall_ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
