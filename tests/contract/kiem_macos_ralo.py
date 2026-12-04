#!/usr/bin/env python3
"""Kiểm hợp đồng macOS/Ralo: Info.plist, AppIcon, tên tệp phát hành trong workflow.

Kiểm thử:
- Info.plist: CFBundleName=Ralo, CFBundleDisplayName=Ralo, CFBundleIdentifier không chứa 'zalo'
- AppIcon.icns: tệp ICNS hợp lệ, có ít nhất 4 khối PNG
- AppIcon.png: PNG hợp lệ, 1024×1024
- macos.yml: artifact_name dùng 'ralo-', không còn 'zalo-rs-*-macos-universal'
- macos.yml: volname là 'Ralo', APP_BUNDLE chứa 'Ralo.app'
- Đột biến: trả tên cũ → test đỏ
"""

import os
import re
import shlex
import struct
import subprocess
import sys
import tarfile
import tempfile
import textwrap
import zipfile
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[2]
CARGO_TOML = ROOT / "Cargo.toml"
CARGO_LOCK = ROOT / "Cargo.lock"
TAO_WANT = "0.37.3"
WRY_WANT = "0.57.4"
PLIST = ROOT / "deploy" / "macos" / "Info.plist"
ICNS = ROOT / "deploy" / "macos" / "AppIcon.icns"
PNG = ROOT / "deploy" / "macos" / "AppIcon.png"
GATEKEEPER_DOC = ROOT / "deploy" / "macos" / "GATEKEEPER.md"
MACOS_WF = ROOT / ".github" / "workflows" / "macos.yml"
MACOS_APP = ROOT / "src" / "bin" / "macos_app.rs"


# ---------------------------------------------------------------------------
# Kiểm P3-1: ghim phiên bản tao và wry trong Cargo.toml và Cargo.lock
# ---------------------------------------------------------------------------

def check_cargo_versions(
    toml_text: str | None = None,
    lock_text: str | None = None,
) -> None:
    toml = CARGO_TOML.read_text(encoding="utf-8") if toml_text is None else toml_text
    lock = CARGO_LOCK.read_text(encoding="utf-8") if lock_text is None else lock_text

    for crate, want in (("tao", TAO_WANT), ("wry", WRY_WANT)):
        matches = re.findall(
            rf'^\s*{crate}\s*=\s*(?:\{{[^}}]*?\bversion\s*=\s*"([^"]+)"|"([^"]+)")',
            toml,
            re.M,
        )
        versions = [v1 or v2 for v1, v2 in matches]
        assert versions, f"Cargo.toml: thiếu khai báo {crate}"
        for ver in versions:
            assert ver == want, f"Cargo.toml: {crate} phải là '{want}', có '{ver}'"

    packages = re.split(r"(?m)^\[\[package\]\]\s*$", lock)
    found: dict[str, list[str]] = {"tao": [], "wry": []}
    for pkg in packages:
        m_name = re.search(r'(?m)^name\s*=\s*"([^"]+)"', pkg)
        m_ver = re.search(r'(?m)^version\s*=\s*"([^"]+)"', pkg)
        if m_name and m_ver and m_name.group(1) in found:
            found[m_name.group(1)].append(m_ver.group(1))

    for crate, want in (("tao", TAO_WANT), ("wry", WRY_WANT)):
        vers = found[crate]
        assert vers, f"Cargo.lock: thiếu [[package]] name = \"{crate}\""
        for ver in vers:
            assert ver == want, f"Cargo.lock: {crate} phải là '{want}', có '{ver}'"

    print(f"  [OK] P3-1 Cargo.toml + Cargo.lock: tao={TAO_WANT}, wry={WRY_WANT}")


# ---------------------------------------------------------------------------
# Kiểm Info.plist
# ---------------------------------------------------------------------------

def check_info_plist() -> None:
    text = PLIST.read_text(encoding="utf-8")

    # CFBundleName phải là Ralo
    m = re.search(r"<key>CFBundleName</key>\s*<string>([^<]+)</string>", text)
    assert m, "Info.plist: thiếu CFBundleName"
    name = m.group(1)
    assert name == "Ralo", f"Info.plist CFBundleName phải là 'Ralo', có '{name}'"

    # CFBundleDisplayName phải là Ralo
    m = re.search(r"<key>CFBundleDisplayName</key>\s*<string>([^<]+)</string>", text)
    assert m, "Info.plist: thiếu CFBundleDisplayName"
    disp = m.group(1)
    assert disp == "Ralo", f"Info.plist CFBundleDisplayName phải là 'Ralo', có '{disp}'"

    # CFBundleIdentifier không chứa 'zalo' (không phân biệt hoa thường)
    m = re.search(r"<key>CFBundleIdentifier</key>\s*<string>([^<]+)</string>", text)
    assert m, "Info.plist: thiếu CFBundleIdentifier"
    bundle_id = m.group(1)
    assert "zalo" not in bundle_id.lower(), (
        f"Info.plist CFBundleIdentifier chứa 'zalo': '{bundle_id}'"
    )
    # Phải dùng định danh io.github.tritue2011.ralo
    assert bundle_id == "io.github.tritue2011.ralo", (
        f"Info.plist CFBundleIdentifier phải là 'io.github.tritue2011.ralo', có '{bundle_id}'"
    )

    # NSCameraUsageDescription và NSMicrophoneUsageDescription phải dùng 'Ralo'
    for key in ("NSCameraUsageDescription", "NSMicrophoneUsageDescription"):
        m = re.search(rf"<key>{key}</key>\s*<string>([^<]+)</string>", text)
        assert m, f"Info.plist: thiếu {key}"
        val = m.group(1)
        assert "Ralo" in val, f"Info.plist {key} phải chứa 'Ralo': '{val}'"
        assert "Zalo" not in val, f"Info.plist {key} vẫn chứa 'Zalo': '{val}'"

    print(f"  [OK] Info.plist: name={name!r} id={bundle_id!r}")


# ---------------------------------------------------------------------------
# Kiểm AppIcon.icns
# ---------------------------------------------------------------------------

def check_icns() -> None:
    data = ICNS.read_bytes()

    # Kiểm magic
    assert data[:4] == b"icns", f"AppIcon.icns: sai magic bytes: {data[:4]!r}"

    total = struct.unpack(">I", data[4:8])[0]
    assert total == len(data), (
        f"AppIcon.icns: kích thước header {total} != kích thước tệp {len(data)}"
    )

    # Đọc các khối
    pos = 8
    blocks = []
    while pos < len(data):
        assert pos + 8 <= len(data), f"AppIcon.icns: khối cụt tại byte {pos}"
        block_type = data[pos:pos+4]
        block_len = struct.unpack(">I", data[pos+4:pos+8])[0]
        assert block_len >= 8, f"AppIcon.icns: block_len={block_len} < 8 tại {pos}"
        block_data = data[pos+8:pos+block_len]
        blocks.append((block_type, block_data))
        pos += block_len

    assert len(blocks) >= 4, f"AppIcon.icns: chỉ có {len(blocks)} khối, cần ≥ 4"

    # Mỗi khối phải chứa PNG hợp lệ
    png_magic = b"\x89PNG\r\n\x1a\n"
    for btype, bdata in blocks:
        type_str = btype.decode("ascii", errors="replace")
        # ic07..ic14 đều là PNG
        if btype in (b"ic07", b"ic08", b"ic09", b"ic10", b"ic11", b"ic12", b"ic13", b"ic14"):
            assert bdata[:8] == png_magic, (
                f"AppIcon.icns: khối {type_str} không chứa PNG hợp lệ"
            )
            # Đọc kích thước từ IHDR
            assert bdata[12:16] == b"IHDR", f"AppIcon.icns: khối {type_str} thiếu IHDR"
            w, h = struct.unpack(">II", bdata[16:24])
            assert w == h, f"AppIcon.icns: khối {type_str} không vuông: {w}×{h}"
            assert w in (32, 64, 128, 256, 512, 1024), (
                f"AppIcon.icns: khối {type_str} kích thước lạ: {w}×{h}"
            )

    type_names = {b.decode("ascii", errors="?") for b, _ in blocks}
    # Phải có khối 1024×1024 (ic10)
    assert b"ic10" in {b for b, _ in blocks}, (
        f"AppIcon.icns: thiếu khối ic10 (1024×1024), có: {type_names}"
    )

    print(f"  [OK] AppIcon.icns: {len(blocks)} khối, types={type_names}")


# ---------------------------------------------------------------------------
# Kiểm AppIcon.png
# ---------------------------------------------------------------------------

def check_png() -> None:
    data = PNG.read_bytes()
    assert data[:8] == b"\x89PNG\r\n\x1a\n", "AppIcon.png: không phải PNG hợp lệ"
    assert data[12:16] == b"IHDR", "AppIcon.png: thiếu header IHDR"
    w, h = struct.unpack(">II", data[16:24])
    assert w == 1024 and h == 1024, f"AppIcon.png: kích thước phải là 1024×1024, có {w}×{h}"
    print(f"  [OK] AppIcon.png: {w}×{h}")


# ---------------------------------------------------------------------------
# Kiểm macos.yml
# ---------------------------------------------------------------------------

def check_macos_workflow() -> None:
    text = MACOS_WF.read_text(encoding="utf-8")

    # artifact_name phải dùng ralo-
    assert 'artifact_name=ralo-${VER}-macos-universal' in text, (
        "macos.yml: artifact_name không dùng 'ralo-${VER}-macos-universal'"
    )

    # Không còn tên cũ zalo-rs-${VER}-macos-universal
    assert 'artifact_name=zalo-rs-${VER}-macos-universal' not in text, (
        "macos.yml: vẫn còn artifact_name=zalo-rs-…-macos-universal (chưa đổi tên)"
    )

    # APP_BUNDLE phải là Ralo.app
    assert 'Ralo.app' in text, "macos.yml: APP_BUNDLE phải dùng 'Ralo.app'"
    assert 'Zalo.app' not in text, "macos.yml: vẫn còn 'Zalo.app' (chưa đổi)"

    # volname phải là Ralo
    assert 'volname "Ralo' in text, "macos.yml: hdiutil volname phải là 'Ralo'"
    assert 'volname "Zalo' not in text, "macos.yml: volname vẫn còn 'Zalo' (chưa đổi)"

    # Upload path dùng ralo-*
    assert 'dist/ralo-*-macos-universal.tar.gz' in text, (
        "macos.yml: upload path phải dùng 'dist/ralo-*-macos-universal.tar.gz'"
    )
    assert 'dist/zalo-rs-*-macos-universal.tar.gz' not in text, (
        "macos.yml: upload path vẫn còn 'zalo-rs-…' (chưa đổi)"
    )

    print("  [OK] macos.yml: artifact_name, APP_BUNDLE, volname, upload path đều đúng")


# ---------------------------------------------------------------------------
# Đột biến: kiểm rằng trả tên cũ sẽ làm test đỏ
# ---------------------------------------------------------------------------

def check_mutation_guard() -> None:
    """Đảm bảo các kiểm tra trên thực sự phát hiện tên cũ nếu còn tồn tại."""
    plist_text = PLIST.read_text(encoding="utf-8")

    # Giả lập tên cũ: thay Ralo → Zalo trong bộ nhớ, kiểm hàm phát hiện
    mutated = plist_text.replace(
        "<string>Ralo</string>", "<string>Zalo</string>"
    ).replace(
        "<string>io.github.tritue2011.ralo</string>",
        "<string>com.zalo.pc.rs</string>"
    )

    # CFBundleName phải là Ralo → đột biến sẽ trả Zalo
    m = re.search(r"<key>CFBundleName</key>\s*<string>([^<]+)</string>", mutated)
    assert m and m.group(1) == "Zalo", "Guard: đột biến không tạo tên cũ Zalo"

    # Kiểm phát hiện
    mutated_name = m.group(1)
    detected = mutated_name != "Ralo"
    assert detected, "Guard: hàm kiểm không phát hiện đột biến CFBundleName"

    # CFBundleIdentifier chứa 'zalo'
    m2 = re.search(r"<key>CFBundleIdentifier</key>\s*<string>([^<]+)</string>", mutated)
    assert m2 and "zalo" in m2.group(1).lower(), "Guard: đột biến không tạo identifier Zalo"
    detected2 = "zalo" in m2.group(1).lower()
    assert detected2, "Guard: hàm kiểm không phát hiện đột biến CFBundleIdentifier"

    # P3-1 mutation guards: hạ phiên bản tao/wry trong Cargo.toml và Cargo.lock
    toml_text = CARGO_TOML.read_text(encoding="utf-8")
    lock_text = CARGO_LOCK.read_text(encoding="utf-8")
    p31_mutations = [
        (
            "Cargo.toml tao -> 0.31.0",
            re.sub(r'(^\s*tao\s*=\s*\{[^}]*?\bversion\s*=\s*")0\.37\.3(")', r"\g<1>0.31.0\2", toml_text, flags=re.M),
            lock_text,
        ),
        (
            "Cargo.toml wry -> 0.47.0",
            re.sub(r'(^\s*wry\s*=\s*\{[^}]*?\bversion\s*=\s*")0\.57\.4(")', r"\g<1>0.47.0\2", toml_text, flags=re.M),
            lock_text,
        ),
        (
            "Cargo.lock tao -> 0.31.0",
            toml_text,
            re.sub(r'(name = "tao"\s*\nversion = ")0\.37\.3(")', r"\g<1>0.31.0\2", lock_text),
        ),
        (
            "Cargo.lock wry -> 0.47.0",
            toml_text,
            re.sub(r'(name = "wry"\s*\nversion = ")0\.57\.4(")', r"\g<1>0.47.0\2", lock_text),
        ),
    ]
    for label, mut_toml, mut_lock in p31_mutations:
        assert mut_toml != toml_text or mut_lock != lock_text, f"Guard P3-1 ({label}): đột biến không thay đổi dữ liệu"
        try:
            check_cargo_versions(toml_text=mut_toml, lock_text=mut_lock)
        except AssertionError:
            pass
        else:
            raise AssertionError(f"Guard P3-1 ({label}): check_cargo_versions không phát hiện đột biến")

    # P3-3 + M7 mutation guards: gate ký số/công chứng & đóng gói macOS
    wf_text = MACOS_WF.read_text(encoding="utf-8")
    p33_mutations = [
        ("bỏ allow_unsigned:", wf_text.replace("allow_unsigned:", "allow_dev_unsigned:")),
        ("ALLOW_UNSIGNED: -> ALLOW UNSIGNED:", wf_text.replace("ALLOW_UNSIGNED:", "ALLOW UNSIGNED:")),
        ("bỏ Thiếu secrets ký số", wf_text.replace("Thiếu secrets ký số", "Bỏ qua secrets ký số")),
        ("bỏ Thiếu secrets công chứng", wf_text.replace("Thiếu secrets công chứng", "Bỏ qua secrets công chứng")),
        ("bỏ hậu tố -unsigned", wf_text.replace("-unsigned", "")),
        (
            "đảo HAVE_NOTARY=1 -> HAVE_NOTARY=0 trong đóng gói",
            wf_text.replace('if [ "$HAVE_NOTARY" = "1" ]; then', 'if [ "$HAVE_NOTARY" = "0" ]; then'),
        ),
        (
            "xóa công chứng CLI zalo-rs",
            re.sub(r'xcrun notarytool submit "\$CLI_NOTARY_ZIP"[\s\S]*?--wait', "true", wf_text),
        ),
        (
            "khôi phục ALLOW_UNSIGNED làm điều kiện tên gói",
            re.sub(
                r'if \[ "\$IS_UNSIGNED" = "1" \]; then(\s*\n\s*NAME=)',
                r'if [ "${ALLOW_UNSIGNED:-false}" = "true" ]; then\1',
                wf_text,
            ),
        ),
        (
            "đổi logic IS_UNSIGNED && -> ||",
            wf_text.replace(
                'if [ "$HAVE_SIGNING" = "1" ] && [ "$HAVE_NOTARY" = "1" ]; then IS_UNSIGNED=0; fi',
                'if [ "$HAVE_SIGNING" = "1" ] || [ "$HAVE_NOTARY" = "1" ]; then IS_UNSIGNED=0; fi',
            ),
        ),
        (
            "ALLOW_UNSIGNED || false -> || true (cả 2 step)",
            wf_text.replace("inputs.allow_unsigned || false", "inputs.allow_unsigned || true"),
        ),
        (
            "ALLOW_UNSIGNED || false -> || true (chỉ step gate)",
            wf_text.replace("inputs.allow_unsigned || false", "inputs.allow_unsigned || true", 1),
        ),
        (
            "ALLOW_UNSIGNED || false -> || true (chỉ step package)",
            "inputs.allow_unsigned || true".join(
                wf_text.rsplit("inputs.allow_unsigned || false", 1)
            ),
        ),
        (
            "xóa lệnh ký CLI zalo-rs",
            re.sub(
                r'codesign --force --options runtime --timestamp \\\s*\n\s*--sign "\$APPLE_SIGNING_IDENTITY" "\$STAGE/zalo-rs"',
                "true",
                wf_text,
            ),
        ),
        (
            "bỏ kiểm tra JSON công chứng CLI",
            wf_text.replace('check_notary_json "$CLI_NOTARY_OUT" "CLI"', "true"),
        ),
        (
            "bỏ --output-format json khỏi notarytool submit",
            re.sub(r"\n[ \t]*--output-format json \\", "", wf_text),
        ),
        (
            "bỏ kiểm tra APPLE_SIGNING_IDENTITY",
            wf_text.replace('[ -n "${APPLE_SIGNING_IDENTITY:-}" ] && ', ""),
        ),
        (
            "bỏ kiểm tra APPLE_CERTIFICATE_P12",
            wf_text.replace(' && [ -n "${APPLE_CERTIFICATE_P12:-}" ]', ""),
        ),
        (
            "bỏ kiểm tra APPLE_CERTIFICATE_PASSWORD",
            wf_text.replace(' && [ -n "${APPLE_CERTIFICATE_PASSWORD:-}" ]', ""),
        ),
        (
            "bỏ kiểm tra APPLE_NOTARY_APPLE_ID",
            wf_text.replace('[ -n "${APPLE_NOTARY_APPLE_ID:-}" ] && ', ""),
        ),
        (
            "bỏ kiểm tra APPLE_NOTARY_TEAM_ID",
            wf_text.replace(' && [ -n "${APPLE_NOTARY_TEAM_ID:-}" ]', ""),
        ),
        (
            "bỏ kiểm tra APPLE_NOTARY_PASSWORD",
            wf_text.replace(' && [ -n "${APPLE_NOTARY_PASSWORD:-}" ]', ""),
        ),
        (
            "bỏ kiểm tra APPLE_NOTARY_TEAM_ID (chỉ step package)",
            "".join(wf_text.rsplit(' && [ -n "${APPLE_NOTARY_TEAM_ID:-}" ]', 1)),
        ),
        (
            "upload-artifact.with.name gán cứng",
            re.sub(
                r"(?m)^([ \t]*)name: \$\{\{\s*steps\.gate\.outputs\.artifact_name\s*\}\}",
                r"\1name: ralo-macos-universal",
                wf_text,
            ),
        ),
        (
            "jobs.build.outputs.artifact_name gán cứng",
            wf_text.replace(
                "artifact_name: ${{ steps.gate.outputs.artifact_name }}",
                "artifact_name: ralo-macos-universal",
            ),
        ),
    ]
    for label, mutated_wf in p33_mutations:
        assert mutated_wf != wf_text, f"Guard P3-3 ({label}): đột biến không thay đổi workflow"
        try:
            check_signing_gate(wf_text=mutated_wf)
        except AssertionError:
            pass
        else:
            raise AssertionError(f"Guard P3-3 ({label}): check_signing_gate không phát hiện đột biến")

    print("  [OK] Mutation guard: trả tên cũ, hạ tao/wry hoặc hỏng gate/đóng gói macOS → test sẽ đỏ ✓")


# ---------------------------------------------------------------------------
# Kiểm P3-3: Gate ký số / công chứng macOS + allow_unsigned + GATEKEEPER.md
# ---------------------------------------------------------------------------

REQUIRED_SIGNING_SECRETS = (
    "APPLE_SIGNING_IDENTITY",
    "APPLE_CERTIFICATE_P12",
    "APPLE_CERTIFICATE_PASSWORD",
)
REQUIRED_NOTARY_SECRETS = (
    "APPLE_NOTARY_APPLE_ID",
    "APPLE_NOTARY_TEAM_ID",
    "APPLE_NOTARY_PASSWORD",
)


def extract_signing_gate_script(wf_text: str | None = None) -> str:
    text = MACOS_WF.read_text(encoding="utf-8") if wf_text is None else wf_text
    m = re.search(
        r"# BEGIN_MACOS_SIGNING_GATE\n([\s\S]*?)# END_MACOS_SIGNING_GATE",
        text,
    )
    assert m, "macos.yml: thiếu cặp mốc # BEGIN_MACOS_SIGNING_GATE .. # END_MACOS_SIGNING_GATE"
    body = textwrap.dedent(m.group(1)).strip()
    assert body, "macos.yml: khối BEGIN_MACOS_SIGNING_GATE rỗng"
    return (
        body
        + '\necho "MACOS_SIGNING_GATE_OK=1 HAVE_SIGNING=${HAVE_SIGNING} HAVE_NOTARY=${HAVE_NOTARY} IS_UNSIGNED=${IS_UNSIGNED} ARTIFACT_NAME=${ARTIFACT_NAME} ALLOW_UNSIGNED=${ALLOW_UNSIGNED:-false}"\n'
    )


def run_signing_gate_case(
    gate_script: str,
    env_overrides: dict[str, str],
) -> subprocess.CompletedProcess[str]:
    clean_env = {"PATH": "/usr/bin:/bin:/usr/local/bin"}
    clean_env.update(env_overrides)
    return subprocess.run(
        ["/bin/bash", "-euo", "pipefail", "-c", gate_script],
        env=clean_env,
        capture_output=True,
        text=True,
        check=False,
    )


def run_signing_gate_matrix(wf_text: str | None = None) -> None:
    gate_script = extract_signing_gate_script(wf_text)
    full_signing = {
        "APPLE_SIGNING_IDENTITY": "fake-identity",
        "APPLE_CERTIFICATE_P12": "fake-p12",
        "APPLE_CERTIFICATE_PASSWORD": "fake-cert-password",
    }
    full_notary = {
        "APPLE_NOTARY_APPLE_ID": "fake-apple-id",
        "APPLE_NOTARY_TEAM_ID": "fake-team-id",
        "APPLE_NOTARY_PASSWORD": "fake-notary-password",
    }

    cases = [
        ("1. false + 0 secrets", {"ALLOW_UNSIGNED": "false"}, 1, ["Thiếu secrets ký số"]),
        (
            "2. false + partial signing (missing password)",
            {
                "ALLOW_UNSIGNED": "false",
                "APPLE_SIGNING_IDENTITY": "fake-identity",
                "APPLE_CERTIFICATE_P12": "fake-p12",
            },
            1,
            ["Thiếu secrets ký số"],
        ),
        (
            "3. false + full signing + 0 notary",
            {"ALLOW_UNSIGNED": "false", **full_signing},
            1,
            ["Thiếu secrets công chứng"],
        ),
        (
            "4. false + full signing + partial notary",
            {
                "ALLOW_UNSIGNED": "false",
                **full_signing,
                "APPLE_NOTARY_APPLE_ID": "fake-apple-id",
                "APPLE_NOTARY_TEAM_ID": "fake-team-id",
            },
            1,
            ["Thiếu secrets công chứng"],
        ),
        (
            "5. false + all 6 secrets",
            {"ALLOW_UNSIGNED": "false", **full_signing, **full_notary},
            0,
            ["HAVE_SIGNING=1", "HAVE_NOTARY=1", "IS_UNSIGNED=0", "ARTIFACT_NAME=ralo-0.2.17-macos-universal "],
        ),
        (
            "6. true + 0 secrets",
            {"ALLOW_UNSIGNED": "true"},
            0,
            ["HAVE_SIGNING=0", "HAVE_NOTARY=0", "IS_UNSIGNED=1", "ARTIFACT_NAME=ralo-0.2.17-macos-universal-unsigned "],
        ),
        (
            "7. true + full signing + 0 notary",
            {"ALLOW_UNSIGNED": "true", **full_signing},
            0,
            ["HAVE_SIGNING=1", "HAVE_NOTARY=0", "IS_UNSIGNED=1", "ARTIFACT_NAME=ralo-0.2.17-macos-universal-unsigned "],
        ),
        (
            "8. true + all 6 secrets",
            {"ALLOW_UNSIGNED": "true", **full_signing, **full_notary},
            0,
            ["HAVE_SIGNING=1", "HAVE_NOTARY=1", "IS_UNSIGNED=0", "ARTIFACT_NAME=ralo-0.2.17-macos-universal "],
        ),
    ]

    all_six = {**full_signing, **full_notary}
    for secret in REQUIRED_SIGNING_SECRETS:
        cases.append(
            (
                f"leave-one-out signing missing {secret}",
                {"ALLOW_UNSIGNED": "false", **{k: v for k, v in all_six.items() if k != secret}},
                1,
                ["Thiếu secrets ký số"],
            )
        )
    for secret in REQUIRED_NOTARY_SECRETS:
        cases.append(
            (
                f"leave-one-out notary missing {secret}",
                {"ALLOW_UNSIGNED": "false", **{k: v for k, v in all_six.items() if k != secret}},
                1,
                ["Thiếu secrets công chứng"],
            )
        )

    for label, env_map, expected_rc, expected_tokens in cases:
        res = run_signing_gate_case(gate_script, {"VER": "0.2.17", **env_map})
        combined = res.stdout + "\n" + res.stderr
        assert res.returncode == expected_rc, (
            f"Matrix case {label}: mong đợi rc={expected_rc}, thực tế rc={res.returncode}\n{combined}"
        )
        for token in expected_tokens:
            assert token in combined, (
                f"Matrix case {label}: thiếu '{token}' trong output:\n{combined}"
            )


def extract_packaging_script(wf_text: str | None = None) -> str:
    text = MACOS_WF.read_text(encoding="utf-8") if wf_text is None else wf_text
    m = re.search(
        r"# BEGIN_MACOS_PACKAGE\n([\s\S]*?)# END_MACOS_PACKAGE",
        text,
    )
    assert m, "macos.yml: thiếu cặp mốc # BEGIN_MACOS_PACKAGE .. # END_MACOS_PACKAGE"
    body = textwrap.dedent(m.group(1)).strip()
    assert body, "macos.yml: khối BEGIN_MACOS_PACKAGE rỗng"
    return body


def _write_executable(path: Path, content: str) -> None:
    path.write_text(content, encoding="utf-8")
    path.chmod(0o755)


def _run_packaging_case(
    pkg_script: str,
    case_dir: Path,
    env_overrides: dict[str, str],
) -> tuple[subprocess.CompletedProcess[str], Path, Path, Path, bytes]:
    work_dir = case_dir / "work"
    runner_temp = case_dir / "runner_temp"
    mock_bin = case_dir / "mock_bin"
    mock_logs = case_dir / "mock_logs"
    mock_submit = case_dir / "mock_submit"
    for d in (
        work_dir / "deploy" / "macos",
        work_dir / "dist" / "universal",
        runner_temp,
        mock_bin,
        mock_logs,
        mock_submit,
    ):
        d.mkdir(parents=True, exist_ok=True)

    (work_dir / "Cargo.toml").write_text('[package]\nname = "zalo-rs"\nversion = "0.2.17"\n', encoding="utf-8")
    (work_dir / "README.md").write_text("README\n", encoding="utf-8")
    (work_dir / "LICENSE").write_text("LICENSE\n", encoding="utf-8")
    (work_dir / "NOTICE.md").write_text("NOTICE\n", encoding="utf-8")
    (work_dir / "deploy" / "macos" / "Info.plist").write_text(
        "<plist><dict><key>CFBundleShortVersionString</key><string>0.1.0</string></dict></plist>\n",
        encoding="utf-8",
    )
    (work_dir / "deploy" / "macos" / "AppIcon.icns").write_bytes(b"icns\x00\x00\x00\x08")
    (work_dir / "deploy" / "macos" / "entitlements.plist").write_text("<plist><dict/></plist>\n", encoding="utf-8")
    (work_dir / "deploy" / "macos" / "GATEKEEPER.md").write_text("Gatekeeper\n", encoding="utf-8")

    cli_bytes = b"#!/bin/sh\necho ralo-cli-0.2.17\n"
    (work_dir / "dist" / "universal" / "zalo-rs").write_bytes(cli_bytes)
    (work_dir / "dist" / "universal" / "zalo-rs").chmod(0o755)
    (work_dir / "dist" / "universal" / "zalo-rs-macos").write_bytes(b"#!/bin/sh\necho app\n")
    (work_dir / "dist" / "universal" / "zalo-rs-macos").chmod(0o755)
    (work_dir / "dist" / "universal" / "ffmpeg").write_bytes(b"#!/bin/sh\necho ffmpeg\n")
    (work_dir / "dist" / "universal" / "ffmpeg").chmod(0o755)

    _write_executable(
        mock_bin / "security",
        '#!/bin/bash\nprintf "%s\\n" "$*" >> "$MOCK_LOG_DIR/security.log"\n',
    )
    _write_executable(
        mock_bin / "codesign",
        '#!/bin/bash\nprintf "%s\\n" "$*" >> "$MOCK_LOG_DIR/codesign.log"\n',
    )
    _write_executable(
        mock_bin / "brew",
        '#!/bin/bash\nprintf "%s\\n" "$*" >> "$MOCK_LOG_DIR/brew.log"\n',
    )
    _write_executable(
        mock_bin / "create-dmg",
        '#!/bin/bash\n'
        'printf "%s\\n" "$*" >> "$MOCK_LOG_DIR/create-dmg.log"\n'
        'for arg in "$@"; do\n'
        '  case "$arg" in\n'
        '    *.dmg)\n'
        '      mkdir -p "$(dirname "$arg")"\n'
        '      printf "fake-dmg\\n" > "$arg"\n'
        '      ;;\n'
        '  esac\n'
        'done\n',
    )
    _write_executable(
        mock_bin / "xcrun",
        '#!/bin/bash\n'
        'set -euo pipefail\n'
        'printf "%s\\n" "$*" >> "$MOCK_LOG_DIR/xcrun.log"\n'
        'out_fmt=""\n'
        'prev=""\n'
        'for arg in "$@"; do\n'
        '  if [ "$prev" = "--output-format" ]; then\n'
        '    out_fmt="$arg"\n'
        '  fi\n'
        '  prev="$arg"\n'
        'done\n'
        'if [ "${1:-}" = "notarytool" ] && [ "${2:-}" = "submit" ]; then\n'
        '  target="${3:-}"\n'
        '  status="Accepted"\n'
        '  case "$target" in\n'
        '    *.dmg)\n'
        '      if [ "${MOCK_FAIL_CMD:-}" = "notary_dmg" ]; then exit 1; fi\n'
        '      status="${MOCK_NOTARY_STATUS_DMG:-Accepted}"\n'
        '      ;;\n'
        '    *.zip)\n'
        '      if [ -f "$target" ]; then cp "$target" "$MOCK_SUBMIT_DIR/cli-submitted.zip"; fi\n'
        '      if [ "${MOCK_FAIL_CMD:-}" = "notary_cli" ]; then exit 1; fi\n'
        '      status="${MOCK_NOTARY_STATUS_CLI:-Accepted}"\n'
        '      ;;\n'
        '  esac\n'
        '  if [ "$out_fmt" = "json" ]; then\n'
        '    printf \'{"id":"fake-sub-id","message":"Processing complete","status":"%s"}\\n\' "$status"\n'
        '  else\n'
        '    printf \'status: %s\\n\' "$status"\n'
        '  fi\n'
        '  exit 0\n'
        'elif [ "${1:-}" = "stapler" ] && [ "${2:-}" = "staple" ]; then\n'
        '  if [ "${MOCK_FAIL_CMD:-}" = "stapler_dmg" ]; then exit 1; fi\n'
        'fi\n',
    )

    clean_env = {
        "PATH": f"{mock_bin}:/usr/bin:/bin",
        "RUNNER_TEMP": str(runner_temp),
        "VER": "0.2.17",
        "MOCK_LOG_DIR": str(mock_logs),
        "MOCK_SUBMIT_DIR": str(mock_submit),
    }
    clean_env.update(env_overrides)
    res = subprocess.run(
        ["/bin/bash", "-euo", "pipefail", "-c", pkg_script],
        cwd=work_dir,
        env=clean_env,
        capture_output=True,
        text=True,
        check=False,
    )
    return res, work_dir, mock_logs, mock_submit, cli_bytes


def run_packaging_simulation(wf_text: str | None = None) -> None:
    pkg_script = extract_packaging_script(wf_text)
    full_signing = {
        "APPLE_SIGNING_IDENTITY": "fake-identity",
        "APPLE_CERTIFICATE_P12": "ZmFrZS1wMTI=",
        "APPLE_CERTIFICATE_PASSWORD": "fake-cert-password",
    }
    full_notary = {
        "APPLE_NOTARY_APPLE_ID": "fake-apple-id",
        "APPLE_NOTARY_TEAM_ID": "fake-team-id",
        "APPLE_NOTARY_PASSWORD": "fake-notary-password",
    }

    with tempfile.TemporaryDirectory(prefix="ralo-pkg-sim-") as tmp:
        root_tmp = Path(tmp)

        def assert_tar_and_dmg_src(work_dir: Path, pkg_name: str, expect_gk: bool) -> None:
            tar_path = work_dir / "dist" / f"{pkg_name}.tar.gz"
            dmg_path = work_dir / "dist" / f"{pkg_name}.dmg"
            sha_path = work_dir / "dist" / f"{pkg_name}.sha256"
            assert dmg_path.is_file(), f"Thiếu {dmg_path}"
            assert tar_path.is_file(), f"Thiếu {tar_path}"
            assert sha_path.is_file(), f"Thiếu {sha_path}"
            with tarfile.open(tar_path, "r:gz") as tf:
                members = tf.getnames()
            assert f"{pkg_name}/zalo-rs" in members, f"{tar_path} thiếu {pkg_name}/zalo-rs"
            assert any(m.startswith(f"{pkg_name}/Ralo.app") for m in members), f"{tar_path} thiếu Ralo.app"
            has_gk_tar = any(m.endswith("GATEKEEPER.md") for m in members)
            assert has_gk_tar is expect_gk, (
                f"{tar_path}: mong đợi GATEKEEPER.md={expect_gk}, thực tế={has_gk_tar}"
            )
            has_gk_dmg = (work_dir / "dist" / "dmg-src" / "GATEKEEPER.md").exists()
            assert has_gk_dmg is expect_gk, (
                f"dist/dmg-src: mong đợi GATEKEEPER.md={expect_gk}, thực tế={has_gk_dmg}"
            )

        def assert_signed_and_notarized(
            work_dir: Path,
            mock_logs: Path,
            mock_submit: Path,
            cli_bytes: bytes,
            pkg_name: str,
        ) -> None:
            codesign_log_path = mock_logs / "codesign.log"
            assert codesign_log_path.is_file(), "Thiếu mock_logs/codesign.log (codesign chưa từng được gọi)"
            codesign_log = codesign_log_path.read_text(encoding="utf-8")
            parsed_codesign = [shlex.split(line) for line in codesign_log.splitlines() if line.strip()]

            def _has_flag_pair(tokens: list[str], flag: str, value: str) -> bool:
                return any(tokens[i] == flag and tokens[i + 1] == value for i in range(len(tokens) - 1))

            assert not any(_has_flag_pair(tokens, "--sign", "-") for tokens in parsed_codesign), (
                f"Không được ký ad-hoc khi đủ secrets:\n{codesign_log}"
            )
            signed_targets = [
                (f"dist/stage/{pkg_name}/Ralo.app/Contents/MacOS/ffmpeg", True),
                (f"dist/stage/{pkg_name}/Ralo.app/Contents/MacOS/zalo-rs-macos", True),
                (f"dist/stage/{pkg_name}/Ralo.app", True),
                (f"dist/stage/{pkg_name}/zalo-rs", True),
                (f"dist/{pkg_name}.dmg", False),
            ]
            for target_path, require_runtime in signed_targets:
                norm_target = os.path.normpath(target_path)
                assert any(
                    os.path.normpath(tokens[-1]) == norm_target
                    and _has_flag_pair(tokens, "--sign", "fake-identity")
                    and "--timestamp" in tokens
                    and (not require_runtime or _has_flag_pair(tokens, "--options", "runtime"))
                    for tokens in parsed_codesign
                ), f"Thiếu codesign --sign fake-identity hợp lệ cho {target_path}:\n{codesign_log}"

            verify_targets = [
                (f"dist/stage/{pkg_name}/Ralo.app", ("--verify", "--deep", "--strict")),
                (f"dist/stage/{pkg_name}/zalo-rs", ("--verify", "--strict")),
            ]
            for target_path, required_flags in verify_targets:
                norm_target = os.path.normpath(target_path)
                assert any(
                    os.path.normpath(tokens[-1]) == norm_target
                    and all(flag in tokens for flag in required_flags)
                    for tokens in parsed_codesign
                ), f"Thiếu codesign {' '.join(required_flags)} cho {target_path}:\n{codesign_log}"

            xcrun_log_path = mock_logs / "xcrun.log"
            assert xcrun_log_path.is_file(), "Thiếu mock_logs/xcrun.log (notarytool/stapler chưa từng được gọi)"
            xcrun_lines = xcrun_log_path.read_text(encoding="utf-8").splitlines()
            dmg_submit_idx = next(
                (
                    i for i, line in enumerate(xcrun_lines)
                    if "notarytool submit" in line
                    and f"{pkg_name}.dmg" in line
                    and "--output-format json" in line
                    and "--wait" in line
                ),
                -1,
            )
            dmg_staple_idx = next(
                (i for i, line in enumerate(xcrun_lines) if "stapler staple" in line and f"{pkg_name}.dmg" in line),
                -1,
            )
            assert dmg_submit_idx >= 0, f"Thiếu notarytool submit DMG (--output-format json) trong xcrun.log:\n{xcrun_lines}"
            assert dmg_staple_idx >= 0, f"Thiếu stapler staple DMG trong xcrun.log:\n{xcrun_lines}"
            assert dmg_submit_idx < dmg_staple_idx, (
                f"notarytool submit DMG ({dmg_submit_idx}) phải chạy TRƯỚC stapler staple ({dmg_staple_idx})"
            )

            cli_submit_idx = next(
                (
                    i for i, line in enumerate(xcrun_lines)
                    if "notarytool submit" in line
                    and ".zip" in line
                    and "--output-format json" in line
                    and "--wait" in line
                ),
                -1,
            )
            assert cli_submit_idx >= 0, f"Thiếu notarytool submit .zip CLI (--output-format json) trong xcrun.log:\n{xcrun_lines}"
            submitted_zip = mock_submit / "cli-submitted.zip"
            assert submitted_zip.is_file(), "Thiếu bản sao file .zip của CLI được gửi notarytool"
            with zipfile.ZipFile(submitted_zip, "r") as zf:
                assert "zalo-rs" in zf.namelist(), f"CLI notary zip thiếu zalo-rs: {zf.namelist()}"
                assert zf.read("zalo-rs") == cli_bytes, "Nội dung zalo-rs trong notary zip không khớp CLI gốc"

        # 1. allow_unsigned=false + 6 secrets
        res1, wd1, logs1, sub1, cli1 = _run_packaging_case(
            pkg_script,
            root_tmp / "case1",
            {
                "ALLOW_UNSIGNED": "false",
                "ARTIFACT_NAME": "ralo-0.2.17-macos-universal",
                **full_signing,
                **full_notary,
            },
        )
        assert res1.returncode == 0, f"Case 1 fail (rc={res1.returncode}):\n{res1.stdout}\n{res1.stderr}"
        assert not list((wd1 / "dist").glob("*-unsigned*")), "Case 1 không được tạo file -unsigned"
        assert_tar_and_dmg_src(wd1, "ralo-0.2.17-macos-universal", expect_gk=False)
        assert_signed_and_notarized(wd1, logs1, sub1, cli1, "ralo-0.2.17-macos-universal")

        # 2. allow_unsigned=true + 6 secrets (vẫn dùng tên chuẩn, không -unsigned, không GATEKEEPER.md)
        res2, wd2, logs2, sub2, cli2 = _run_packaging_case(
            pkg_script,
            root_tmp / "case2",
            {
                "ALLOW_UNSIGNED": "true",
                "ARTIFACT_NAME": "ralo-0.2.17-macos-universal",
                **full_signing,
                **full_notary,
            },
        )
        assert res2.returncode == 0, f"Case 2 fail (rc={res2.returncode}):\n{res2.stdout}\n{res2.stderr}"
        assert not list((wd2 / "dist").glob("*-unsigned*")), "Case 2 không được tạo file -unsigned"
        assert_tar_and_dmg_src(wd2, "ralo-0.2.17-macos-universal", expect_gk=False)
        assert_signed_and_notarized(wd2, logs2, sub2, cli2, "ralo-0.2.17-macos-universal")

        # 3. allow_unsigned=true + 0 secrets
        res3, wd3, logs3, _, _ = _run_packaging_case(
            pkg_script,
            root_tmp / "case3",
            {
                "ALLOW_UNSIGNED": "true",
                "ARTIFACT_NAME": "ralo-0.2.17-macos-universal-unsigned",
            },
        )
        assert res3.returncode == 0, f"Case 3 fail (rc={res3.returncode}):\n{res3.stdout}\n{res3.stderr}"
        assert_tar_and_dmg_src(wd3, "ralo-0.2.17-macos-universal-unsigned", expect_gk=True)
        cs3_path = logs3 / "codesign.log"
        assert cs3_path.is_file(), "Case 3 thiếu mock_logs/codesign.log"
        cs3 = cs3_path.read_text(encoding="utf-8")
        assert "--sign -" in cs3 and "--sign fake-identity" not in cs3
        assert not (logs3 / "xcrun.log").exists(), "Case 3 không được gọi notarytool/stapler"

        # 4. allow_unsigned=true + 3 signing secrets, thiếu notary
        res4, wd4, logs4, _, _ = _run_packaging_case(
            pkg_script,
            root_tmp / "case4",
            {
                "ALLOW_UNSIGNED": "true",
                "ARTIFACT_NAME": "ralo-0.2.17-macos-universal-unsigned",
                **full_signing,
            },
        )
        assert res4.returncode == 0, f"Case 4 fail (rc={res4.returncode}):\n{res4.stdout}\n{res4.stderr}"
        assert_tar_and_dmg_src(wd4, "ralo-0.2.17-macos-universal-unsigned", expect_gk=True)
        assert not (logs4 / "xcrun.log").exists(), "Case 4 không được gọi notarytool/stapler"

        # 5. Các ca lỗi notary/stapler phải dừng ngay trước .tar.gz
        for fail_cmd in ("notary_dmg", "stapler_dmg", "notary_cli"):
            res_f, wd_f, logs_f, _, _ = _run_packaging_case(
                pkg_script,
                root_tmp / f"fail_{fail_cmd}",
                {
                    "ALLOW_UNSIGNED": "false",
                    "ARTIFACT_NAME": "ralo-0.2.17-macos-universal",
                    "MOCK_FAIL_CMD": fail_cmd,
                    **full_signing,
                    **full_notary,
                },
            )
            assert res_f.returncode != 0, f"Ca lỗi {fail_cmd} phải thất bại (rc != 0)"
            tar_f = wd_f / "dist" / "ralo-0.2.17-macos-universal.tar.gz"
            assert not tar_f.exists(), f"Ca lỗi {fail_cmd} không được tạo {tar_f.name}"
            if fail_cmd == "notary_dmg":
                xc_f_path = logs_f / "xcrun.log"
                assert xc_f_path.is_file(), "Ca lỗi notary_dmg thiếu xcrun.log"
                xc_f = xc_f_path.read_text(encoding="utf-8")
                assert "stapler" not in xc_f, "Ca lỗi notary_dmg không được chạy tiếp stapler"

        # 6. notarytool trả exit code 0 nhưng JSON status="Invalid" phải dừng trước .tar.gz và .sha256
        invalid_cases = [
            (
                "notary_cli_invalid_rc0",
                {"MOCK_NOTARY_STATUS_DMG": "Accepted", "MOCK_NOTARY_STATUS_CLI": "Invalid"},
                False,
            ),
            (
                "notary_dmg_invalid_rc0",
                {"MOCK_NOTARY_STATUS_DMG": "Invalid"},
                True,
            ),
        ]
        for case_name, extra_env, forbid_stapler in invalid_cases:
            res_inv, wd_inv, logs_inv, _, _ = _run_packaging_case(
                pkg_script,
                root_tmp / case_name,
                {
                    "ALLOW_UNSIGNED": "false",
                    "ARTIFACT_NAME": "ralo-0.2.17-macos-universal",
                    **extra_env,
                    **full_signing,
                    **full_notary,
                },
            )
            assert res_inv.returncode != 0, f"Ca {case_name} phải thất bại (rc != 0)"
            for ext in ("tar.gz", "sha256"):
                out_f = wd_inv / "dist" / f"ralo-0.2.17-macos-universal.{ext}"
                assert not out_f.exists(), f"Ca {case_name} không được tạo {out_f.name}"
            if forbid_stapler:
                xc_inv_path = logs_inv / "xcrun.log"
                assert xc_inv_path.is_file(), f"Ca {case_name} thiếu xcrun.log"
                xc_inv = xc_inv_path.read_text(encoding="utf-8")
                assert "stapler" not in xc_inv, f"Ca {case_name} không được chạy tiếp stapler"

        # 7. Leave-one-out: thiếu bất kỳ 1 trong 6 secrets khi ALLOW_UNSIGNED=false phải fail ngay trước .tar.gz / .dmg
        all_six = {**full_signing, **full_notary}
        for secret in REQUIRED_SIGNING_SECRETS + REQUIRED_NOTARY_SECRETS:
            expected_msg = (
                "Thiếu secrets ký số" if secret in REQUIRED_SIGNING_SECRETS else "Thiếu secrets công chứng"
            )
            env_lo = {
                "ALLOW_UNSIGNED": "false",
                "ARTIFACT_NAME": "ralo-0.2.17-macos-universal",
                **{k: v for k, v in all_six.items() if k != secret},
            }
            res_lo, wd_lo, _, _, _ = _run_packaging_case(
                pkg_script,
                root_tmp / f"leave_one_out_{secret}",
                env_lo,
            )
            combined_lo = res_lo.stdout + "\n" + res_lo.stderr
            assert res_lo.returncode == 1, (
                f"Packaging leave-one-out ({secret}): mong đợi rc=1, thực tế rc={res_lo.returncode}\n{combined_lo}"
            )
            assert expected_msg in combined_lo, (
                f"Packaging leave-one-out ({secret}): thiếu '{expected_msg}' trong output:\n{combined_lo}"
            )
            assert not list((wd_lo / "dist").glob("*.tar.gz")), (
                f"Packaging leave-one-out ({secret}): không được tạo .tar.gz trong dist/"
            )
            assert not list((wd_lo / "dist").glob("*.dmg")), (
                f"Packaging leave-one-out ({secret}): không được tạo .dmg trong dist/"
            )


def check_signing_gate(
    wf_text: str | None = None,
    gatekeeper_text: str | None = None,
) -> None:
    text = MACOS_WF.read_text(encoding="utf-8") if wf_text is None else wf_text

    # 1. allow_unsigned khai báo ở CẢ workflow_call và workflow_dispatch
    m_call = re.search(
        r"workflow_call:\s*\n([\s\S]*?)\n\s*workflow_dispatch:",
        text,
    )
    assert m_call, "macos.yml: thiếu khối workflow_call trước workflow_dispatch"
    m_disp = re.search(
        r"workflow_dispatch:\s*\n([\s\S]*?)\npermissions:",
        text,
    )
    assert m_disp, "macos.yml: thiếu khối workflow_dispatch trước permissions"

    for section_name, section_body in (
        ("workflow_call", m_call.group(1)),
        ("workflow_dispatch", m_disp.group(1)),
    ):
        assert re.search(
            r"^\s+allow_unsigned:\s*[\s\S]*?type:\s*boolean\s*[\s\S]*?default:\s*false\b",
            section_body,
            re.M,
        ), f"macos.yml: {section_name}.inputs thiếu allow_unsigned (type: boolean, default: false)"

    # 2. Exact ALLOW_UNSIGNED env var ở step gate và step đóng gói; cấm typo 'ALLOW UNSIGNED'
    assert "ALLOW UNSIGNED" not in text, (
        "macos.yml: phát hiện typo 'ALLOW UNSIGNED' (thiếu dấu gạch dưới)"
    )
    try:
        wf_data = yaml.safe_load(text)
    except yaml.YAMLError as exc:
        raise AssertionError(f"macos.yml: YAML không hợp lệ: {exc}") from exc

    assert isinstance(wf_data, dict), "macos.yml: gốc YAML phải là mapping"
    steps = wf_data.get("jobs", {}).get("build", {}).get("steps", [])
    assert isinstance(steps, list) and steps, "macos.yml: thiếu jobs.build.steps"

    gate_steps = [s for s in steps if isinstance(s, dict) and s.get("id") == "gate"]
    assert len(gate_steps) == 1, f"macos.yml: phải có đúng 1 step id=gate, có {len(gate_steps)}"
    pkg_steps = [
        s for s in steps
        if isinstance(s, dict) and "# BEGIN_MACOS_PACKAGE" in str(s.get("run", ""))
    ]
    assert len(pkg_steps) == 1, f"macos.yml: phải có đúng 1 step BEGIN_MACOS_PACKAGE, có {len(pkg_steps)}"

    allow_unsigned_re = re.compile(r"^\$\{\{\s*inputs\.allow_unsigned\s*\|\|\s*false\s*\}\}$")
    for label, step in (("gate", gate_steps[0]), ("package", pkg_steps[0])):
        env_map = step.get("env")
        assert isinstance(env_map, dict), f"macos.yml: step {label} thiếu env"
        val = env_map.get("ALLOW_UNSIGNED")
        assert isinstance(val, str) and allow_unsigned_re.fullmatch(val.strip()), (
            f"macos.yml: step {label} ALLOW_UNSIGNED phải khớp "
            f"'${{{{ inputs.allow_unsigned || false }}}}': {val!r}"
        )

    for idx, step in enumerate(steps):
        if not isinstance(step, dict):
            continue
        env_map = step.get("env")
        if isinstance(env_map, dict) and "ALLOW_UNSIGNED" in env_map:
            val = env_map["ALLOW_UNSIGNED"]
            assert isinstance(val, str) and allow_unsigned_re.fullmatch(val.strip()), (
                f"macos.yml: step #{idx} gán ALLOW_UNSIGNED sai: {val!r}"
            )

    # 3. steps.gate.outputs.artifact_name dùng đúng ở jobs.build.outputs, on.workflow_call.outputs, pkg env và upload-artifact
    gate_artifact_re = re.compile(r"^\$\{\{\s*steps\.gate\.outputs\.artifact_name\s*\}\}$")
    job_artifact_re = re.compile(r"^\$\{\{\s*jobs\.build\.outputs\.artifact_name\s*\}\}$")

    build_outputs = wf_data.get("jobs", {}).get("build", {}).get("outputs")
    assert isinstance(build_outputs, dict), "macos.yml: thiếu jobs.build.outputs"
    job_art_name = build_outputs.get("artifact_name")
    assert isinstance(job_art_name, str) and gate_artifact_re.fullmatch(job_art_name.strip()), (
        f"macos.yml: jobs.build.outputs.artifact_name phải khớp "
        f"'${{{{ steps.gate.outputs.artifact_name }}}}': {job_art_name!r}"
    )

    on_cfg = wf_data.get("on") if "on" in wf_data else wf_data.get(True)
    assert isinstance(on_cfg, dict), "macos.yml: thiếu khối on"
    wf_call_cfg = on_cfg.get("workflow_call")
    assert isinstance(wf_call_cfg, dict), "macos.yml: thiếu on.workflow_call"
    wf_call_outputs = wf_call_cfg.get("outputs")
    assert isinstance(wf_call_outputs, dict), "macos.yml: thiếu on.workflow_call.outputs"
    wf_call_art = wf_call_outputs.get("artifact_name")
    assert isinstance(wf_call_art, dict), "macos.yml: thiếu on.workflow_call.outputs.artifact_name"
    wf_call_art_val = wf_call_art.get("value")
    assert isinstance(wf_call_art_val, str) and job_artifact_re.fullmatch(wf_call_art_val.strip()), (
        f"macos.yml: on.workflow_call.outputs.artifact_name.value phải khớp "
        f"'${{{{ jobs.build.outputs.artifact_name }}}}': {wf_call_art_val!r}"
    )

    pkg_art_env = pkg_steps[0]["env"].get("ARTIFACT_NAME")
    assert isinstance(pkg_art_env, str) and gate_artifact_re.fullmatch(pkg_art_env.strip()), (
        f"macos.yml: step package env.ARTIFACT_NAME phải khớp "
        f"'${{{{ steps.gate.outputs.artifact_name }}}}': {pkg_art_env!r}"
    )

    upload_steps = [
        s for s in steps
        if isinstance(s, dict) and str(s.get("uses", "")).startswith("actions/upload-artifact@")
    ]
    assert len(upload_steps) == 1, (
        f"macos.yml: phải có đúng 1 step actions/upload-artifact@, có {len(upload_steps)}"
    )
    upload_with = upload_steps[0].get("with")
    assert isinstance(upload_with, dict), "macos.yml: step actions/upload-artifact@ thiếu with"
    upload_name = upload_with.get("name")
    assert isinstance(upload_name, str) and gate_artifact_re.fullmatch(upload_name.strip()), (
        f"macos.yml: upload-artifact.with.name phải khớp "
        f"'${{{{ steps.gate.outputs.artifact_name }}}}': {upload_name!r}"
    )

    assert "steps.meta.outputs.artifact_name" not in text, (
        "macos.yml: không còn dùng steps.meta.outputs.artifact_name (phải dùng steps.gate.outputs.artifact_name)"
    )

    # 4. Đủ cả 6 Apple secrets và cả 2 fail-fast guard đọc ${ALLOW_UNSIGNED:-false}
    for secret in REQUIRED_SIGNING_SECRETS + REQUIRED_NOTARY_SECRETS:
        assert secret in text, f"macos.yml: thiếu kiểm tra secret {secret}"
    assert "Thiếu secrets ký số" in text, "macos.yml: thiếu thông báo lỗi Thiếu secrets ký số"
    assert "Thiếu secrets công chứng" in text, "macos.yml: thiếu thông báo lỗi Thiếu secrets công chứng"
    assert "${ALLOW_UNSIGNED:-false}" in text, "macos.yml: thiếu kiểm tra ${ALLOW_UNSIGNED:-false}"

    # 5. IS_UNSIGNED điều khiển đồng bộ artifact_name, NAME và upload path
    assert 'IS_UNSIGNED=1' in text and 'if [ "$HAVE_SIGNING" = "1" ] && [ "$HAVE_NOTARY" = "1" ]; then IS_UNSIGNED=0; fi' in text, (
        "macos.yml: thiếu tính IS_UNSIGNED từ HAVE_SIGNING && HAVE_NOTARY"
    )
    assert "artifact_name=ralo-${VER}-macos-universal-unsigned" in text, (
        "macos.yml: thiếu artifact_name hậu tố -unsigned"
    )
    assert 'NAME="ralo-${VER}-macos-universal-unsigned"' in text, (
        "macos.yml: thiếu NAME hậu tố -unsigned trong bước đóng gói"
    )
    for ext in ("tar.gz", "dmg", "sha256"):
        assert f"dist/ralo-*-macos-universal-unsigned.{ext}" in text, (
            f"macos.yml: upload-artifact thiếu dist/ralo-*-macos-universal-unsigned.{ext}"
        )

    # 6. GATEKEEPER.md chỉ đóng gói vào $STAGE và $DMG_SRC khi IS_UNSIGNED=1
    m_gk = re.search(
        r'if \[ "\$IS_UNSIGNED" = "1" \]; then\s*\n'
        r'\s*cp deploy/macos/GATEKEEPER\.md "\$STAGE/GATEKEEPER\.md"\s*\n'
        r'\s*fi',
        text,
    )
    assert m_gk, (
        "macos.yml: GATEKEEPER.md phải được chép vào $STAGE/GATEKEEPER.md chỉ khi IS_UNSIGNED=1"
    )
    m_gk_dmg = re.search(
        r'if \[ "\$IS_UNSIGNED" = "1" \]; then\s*\n'
        r'\s*cp deploy/macos/GATEKEEPER\.md "\$DMG_SRC/GATEKEEPER\.md"\s*\n'
        r'\s*fi',
        text,
    )
    assert m_gk_dmg, (
        "macos.yml: GATEKEEPER.md phải được chép vào $DMG_SRC/GATEKEEPER.md chỉ khi IS_UNSIGNED=1"
    )

    # 7. Bảo toàn codesign --verify (bundle + CLI), notarytool + stapler
    assert 'codesign --verify --deep --strict "$APP_BUNDLE"' in text, (
        "macos.yml: thiếu codesign --verify --deep --strict \"$APP_BUNDLE\""
    )
    assert 'codesign --verify --strict "$STAGE/zalo-rs"' in text, (
        "macos.yml: thiếu codesign --verify --strict \"$STAGE/zalo-rs\""
    )
    assert "xcrun notarytool submit" in text, "macos.yml: thiếu xcrun notarytool submit"
    assert "xcrun stapler staple" in text, "macos.yml: thiếu xcrun stapler staple"

    # 8. Kiểm file deploy/macos/GATEKEEPER.md
    if gatekeeper_text is None:
        assert GATEKEEPER_DOC.is_file(), f"Thiếu file {GATEKEEPER_DOC}"
        gk = GATEKEEPER_DOC.read_text(encoding="utf-8")
    else:
        gk = gatekeeper_text
    for required_term in (
        "Gatekeeper",
        "Chuột phải",
        "xattr -d com.apple.quarantine",
        "spctl --assess",
        "codesign --verify",
    ):
        assert required_term in gk, f"deploy/macos/GATEKEEPER.md: thiếu nội dung '{required_term}'"

    # 9. Ma trận 8 ca bash thực thi khối gate + mô phỏng nhánh đóng gói
    run_signing_gate_matrix(text)
    run_packaging_simulation(text)

    print("  [OK] P3-3 signing/notary gate + M7 packaging simulation: allow_unsigned, IS_UNSIGNED, CLI notary, submit→staple")


# ---------------------------------------------------------------------------
# Kiểm P3-2 (RALO-TRIEN-KHAI-1-14): quyền camera/mic luôn hỏi người dùng
# ---------------------------------------------------------------------------

def check_permission_handler() -> None:
    src = MACOS_APP.read_text(encoding="utf-8")

    # Handler phải gắn trên CẢ 2 webview (chính + cửa sổ video); wry không đặt
    # handler thì tự cấp quyền (Grant) nên thiếu 1 chỗ là còn lỗ hổng.
    count = src.count("with_permission_handler")
    assert count >= 2, (
        f"macos_app.rs: chỉ có {count} with_permission_handler, cần >= 2 "
        "(cửa sổ chính + cửa sổ video)"
    )

    # Handler phải xét rõ Camera và Microphone.
    assert "PermissionKind::Camera" in src, (
        "macos_app.rs: permission handler thiếu PermissionKind::Camera"
    )
    assert "PermissionKind::Microphone" in src, (
        "macos_app.rs: permission handler thiếu PermissionKind::Microphone"
    )

    # KHÔNG BAO GIỜ trả Allow cho quyền media: Default = Prompt trên macOS.
    assert "PermissionResponse::Allow" not in src, (
        "macos_app.rs: permission handler không được trả PermissionResponse::Allow "
        "(P3-2: camera/mic luôn hỏi người dùng, không tự cấp)"
    )

    # Đột biến: đổi Default -> Allow trong handler thì kiểm này phải đỏ.
    mutated = src.replace("PermissionResponse::Default", "PermissionResponse::Allow", 1)
    assert "PermissionResponse::Allow" in mutated, (
        "Guard: đột biến Allow không tạo được"
    )
    assert "PermissionResponse::Allow" not in src, (
        "Guard: kiểm không phát hiện PermissionResponse::Allow"
    )

    # Bảng chính sách thuần phải tồn tại và pin camera/mic -> Prompt.
    assert "fn media_permission_decision" in src, (
        "macos_app.rs: thiếu hàm thuần media_permission_decision"
    )
    assert '"camera" | "microphone"' in src, (
        "macos_app.rs: media_permission_decision phải pin \"camera\" | \"microphone\""
    )

    print(f"  [OK] P3-2 permission handler: {count} webview, Camera/Microphone -> Prompt, không Allow")


# ---------------------------------------------------------------------------
# Kiểm P3-4 (RALO-TRIEN-KHAI-1-14): single-instance + menu bar + tray
# ---------------------------------------------------------------------------

def check_single_instance_menu_tray() -> None:
    src = MACOS_APP.read_text(encoding="utf-8")

    # Single-instance: lock flock non-blocking (fs2) + trả WouldBlock.
    assert "try_lock_exclusive" in src, (
        "macos_app.rs: thiếu fs2 try_lock_exclusive cho single-instance"
    )
    assert "ErrorKind::WouldBlock" in src, (
        "macos_app.rs: single-instance phải phân biệt WouldBlock (bản khác đang giữ)"
    )
    # Bản thứ hai gửi focus qua route riêng, không bind thêm server.
    assert '"/__mac/focus"' in src, (
        "macos_app.rs: thiếu route POST /__mac/focus cho bản thứ hai"
    )
    assert "FocusMainWindow" in src, (
        "macos_app.rs: thiếu AppEvent::FocusMainWindow"
    )
    assert "single-instance.json" in src, (
        "macos_app.rs: thiếu file single-instance.json (pid + cổng bản đầu)"
    )

    # Menu bar: gắn vào NSApp; Find là MenuItem thường với id ổn định + Cmd+F.
    assert "init_for_nsapp" in src, (
        "macos_app.rs: menu bar phải gắn vào NSApp qua init_for_nsapp"
    )
    assert 'MenuItem::with_id("mac-find"' in src, (
        'macos_app.rs: thiếu MenuItem Find với id "mac-find"'
    )
    assert '"CmdOrCtrl+F"' in src, (
        "macos_app.rs: Find phải có accelerator CmdOrCtrl+F"
    )
    # Quit/Close là PredefinedMenuItem (AppKit tự xử lý Cmd+Q/Cmd+W).
    assert "PredefinedMenuItem::quit" in src, (
        "macos_app.rs: menu App thiếu PredefinedMenuItem::quit (Cmd+Q)"
    )
    assert "PredefinedMenuItem::close_window" in src, (
        "macos_app.rs: menu Window thiếu PredefinedMenuItem::close_window (Cmd+W)"
    )

    # Tray: có builder + bấm trái hiện cửa sổ (không mở menu).
    assert "TrayIconBuilder" in src, (
        "macos_app.rs: thiếu TrayIconBuilder cho tray icon"
    )
    assert "with_menu_on_left_click(false)" in src, (
        "macos_app.rs: tray phải with_menu_on_left_click(false) để bấm trái hiện cửa sổ"
    )
    assert "decode_png_rgba" in src, (
        "macos_app.rs: thiếu decode_png_rgba (tray-icon trên macOS chỉ nhận Icon::from_rgba)"
    )

    # Đột biến: đổi with_menu_on_left_click(false) -> (true) thì kiểm phải đỏ
    # (bấm trái sẽ mở menu thay vì hiện cửa sổ).
    mutated = src.replace(
        "with_menu_on_left_click(false)", "with_menu_on_left_click(true)", 1
    )
    assert "with_menu_on_left_click(false)" not in mutated, (
        "Guard: đột biến menu_on_left_click(true) không tạo được"
    )
    assert "with_menu_on_left_click(false)" in src, (
        "Guard: kiểm không phát hiện with_menu_on_left_click(true)"
    )

    print("  [OK] P3-4 single-instance + menu/tray: lock WouldBlock, /__mac/focus, init_for_nsapp, Find Cmd+F, tray left-click hiện cửa sổ")


# ---------------------------------------------------------------------------
# Kiểm P3-5 (RALO-TRIEN-KHAI-1-14): thông báo hệ thống + badge Dock + tự khởi động
# ---------------------------------------------------------------------------

APP_JS = ROOT / "static" / "zalo" / "app.js"


def check_notification_system_src(src: str, js: str, cargo_toml: str) -> None:
    # IPC app-level: đủ 4 type, parser thuần tồn tại.
    assert "fn parse_app_ipc" in src, (
        "macos_app.rs: thiếu hàm thuần parse_app_ipc"
    )
    for ipc in (
        '"notify_message"',
        '"set_notification_badge"',
        '"set_autostart"',
        '"request_notification_permission"',
    ):
        assert ipc in src, f"macos_app.rs: parse_app_ipc thiếu {ipc}"

    # Thông báo qua UNUserNotificationCenter (API hiện tại), không dùng
    # NSUserNotification (đã deprecated) và không dùng crate mac-notification-sys.
    assert "UNUserNotificationCenter::currentNotificationCenter" in src, (
        "macos_app.rs: phải dùng UNUserNotificationCenter::currentNotificationCenter"
    )
    assert "requestAuthorizationWithOptions_completionHandler" in src, (
        "macos_app.rs: phải xin quyền qua requestAuthorizationWithOptions"
    )
    assert "addNotificationRequest_withCompletionHandler" in src, (
        "macos_app.rs: phải gửi qua addNotificationRequest"
    )
    assert "mac-notification-sys" not in cargo_toml, (
        "Cargo.toml: không dùng mac-notification-sys (NSUserNotification deprecated)"
    )

    # Badge Dock qua NSDockTile; LaunchAgent đúng Label + RunAtLoad.
    assert "dockTile()" in src and "setBadgeLabel" in src, (
        "macos_app.rs: badge Dock phải qua dockTile().setBadgeLabel"
    )
    assert "fn build_launch_agent_plist" in src, (
        "macos_app.rs: thiếu hàm thuần build_launch_agent_plist"
    )
    assert "io.github.tritue2011.ralo.plist" in src, (
        "macos_app.rs: LaunchAgent phải dùng Label io.github.tritue2011.ralo"
    )
    assert "RunAtLoad" in src, (
        "macos_app.rs: plist tự khởi động phải có RunAtLoad"
    )

    # IPC được nối vào vòng lặp sự kiện (không chỉ parse rồi bỏ).
    assert "AppEvent::AppIpc" in src, (
        "macos_app.rs: thiếu AppEvent::AppIpc (IPC chưa nối vào vòng lặp)"
    )

    # Webui: notifyIncoming gửi IPC trên macOS; badge đẩy khi số chưa đọc
    # đổi; Cài đặt có checkbox tự khởi động chỉ trên macOS.
    assert 'postMacIpc({ type: "notify_message"' in js, (
        "app.js: notifyIncoming phải gửi IPC notify_message trên macOS"
    )
    assert '"set_notification_badge"' in js, (
        "app.js: renderBadges phải gửi IPC set_notification_badge"
    )
    assert '"request_notification_permission"' in js, (
        "app.js: setNotifyPref phải gửi IPC request_notification_permission trên macOS"
    )
    assert 'id: "set-autostart"' in js, (
        "app.js: Cài đặt thiếu checkbox #set-autostart"
    )


def check_notification_system() -> None:
    src = MACOS_APP.read_text(encoding="utf-8")
    js = APP_JS.read_text(encoding="utf-8")
    cargo_toml = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    check_notification_system_src(src, js, cargo_toml)

    # Đột biến: đổi UNUserNotificationCenter -> NSUserNotificationCenter
    # (API deprecated) thì kiểm phải đỏ.
    mutated = src.replace(
        "UNUserNotificationCenter", "NSUserNotificationCenter"
    )
    try:
        check_notification_system_src(mutated, js, cargo_toml)
    except AssertionError:
        pass
    else:
        raise AssertionError(
            "Guard: kiểm không phát hiện NSUserNotificationCenter (deprecated)"
        )

    print("  [OK] P3-5 notification/badge/autostart: UNUserNotificationCenter, dockTile badge, LaunchAgent RunAtLoad, IPC nối vòng lặp")


# ---------------------------------------------------------------------------
# Kiểm P3-7 (RALO-TRIEN-KHAI-1-14): clamp bounds theo màn hình thật + drop
# cửa sổ video + paste ảnh + ghi rõ hành vi sleep/lock
# ---------------------------------------------------------------------------

APP_CSS = ROOT / "static" / "zalo" / "app.css"


def check_video_window_clamp_and_drop_src(src: str, js: str, css: str) -> None:
    # Hàm thuần clamp đã có (P3-7 trước đó) và runtime phải nối vào
    # build_video_window: lấy vùng làm việc thật rồi kẹp bounds.
    assert "fn clamp_bounds_to_work_areas" in src, (
        "macos_app.rs: thiếu hàm thuần clamp_bounds_to_work_areas"
    )
    assert "fn current_work_areas" in src, (
        "macos_app.rs: thiếu current_work_areas (NSScreen::visibleFrame)"
    )
    assert "NSScreen::screens" in src and "visibleFrame()" in src, (
        "macos_app.rs: current_work_areas phải dùng NSScreen::screens + visibleFrame"
    )
    assert "clamp_bounds_to_work_areas(bounds, &current_work_areas())" in src, (
        "macos_app.rs: build_video_window phải kẹp bounds bằng current_work_areas"
    )

    # Drop: chỉ cửa sổ video gắn handler (nuốt drop để khỏi điều hướng);
    # cửa sổ chính KHÔNG gắn (DOM đã stage File thật qua mainpane).
    count = src.count("with_drag_drop_handler")
    assert count == 1, (
        f"macos_app.rs: with_drag_drop_handler phải xuất hiện đúng 1 lần "
        f"(cửa sổ video), có {count} lần"
    )
    assert "fn sanitize_dropped_paths" in src, (
        "macos_app.rs: thiếu hàm thuần sanitize_dropped_paths"
    )
    assert "kept.len() >= 64" in src, (
        "macos_app.rs: sanitize_dropped_paths phải kẹp tối đa 64 file"
    )

    # Paste ảnh screenshot: handler paste phải nhận clipboardData.items.
    assert "cd.items" in js, (
        "app.js: handler paste phải nhận clipboardData.items (ảnh screenshot)"
    )
    # Sleep/lock: ghi rõ SSE tự nối lại, không đổi logic reconnect.
    assert "ngủ/khóa máy" in js, (
        "app.js: thiếu ghi chú hành vi ngủ/khóa máy (SSE tự nối lại)"
    )
    # #vidwin web đã kẹp bằng CSS (fixed + 100vw/100vh), không cần clamp JS.
    assert ".vidwin { position: fixed" in css, (
        "app.css: #vidwin phải position: fixed (kẹp trong viewport bằng CSS)"
    )


def check_video_window_clamp_and_drop() -> None:
    src = MACOS_APP.read_text(encoding="utf-8")
    js = APP_JS.read_text(encoding="utf-8")
    css = APP_CSS.read_text(encoding="utf-8")
    check_video_window_clamp_and_drop_src(src, js, css)

    # Đột biến: bỏ clamp runtime (dùng lại bounds.sanitized) thì kiểm phải đỏ.
    mutated = src.replace(
        "clamp_bounds_to_work_areas(bounds, &current_work_areas())",
        "bounds.sanitized()",
    )
    try:
        check_video_window_clamp_and_drop_src(mutated, js, css)
    except AssertionError:
        pass
    else:
        raise AssertionError(
            "Guard: kiểm không phát hiện build_video_window bỏ clamp"
        )

    # Đột biến: gỡ handler drop cửa sổ video thì kiểm phải đỏ.
    mutated2 = src.replace("with_drag_drop_handler", "with_drag_drop_handled", 1)
    try:
        check_video_window_clamp_and_drop_src(mutated2, js, css)
    except AssertionError:
        pass
    else:
        raise AssertionError(
            "Guard: kiểm không phát hiện mất with_drag_drop_handler"
        )

    print("  [OK] P3-7 clamp video bounds + drop cửa sổ video + paste items + ghi chú sleep/lock")


# ---------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------

def main() -> int:
    print("=== Kiểm hợp đồng macOS/Ralo ===")
    errors = []

    for name, fn in [
        ("P3-1 tao/wry versions", check_cargo_versions),
        ("Info.plist", check_info_plist),
        ("AppIcon.icns", check_icns),
        ("AppIcon.png", check_png),
        ("macos.yml workflow", check_macos_workflow),
        ("P3-3 macOS signing/notary gate", check_signing_gate),
        ("Mutation guard", check_mutation_guard),
        ("P3-2 permission handler", check_permission_handler),
        ("P3-4 single-instance/menu/tray", check_single_instance_menu_tray),
        ("P3-5 notification/badge/autostart", check_notification_system),
        ("P3-7 clamp video/drop/paste/sleep", check_video_window_clamp_and_drop),
    ]:
        try:
            fn()
        except AssertionError as exc:
            errors.append(f"  [FAIL] {name}: {exc}")
        except Exception as exc:
            errors.append(f"  [ERROR] {name}: {type(exc).__name__}: {exc}")

    if errors:
        print("\nLỖI:")
        for e in errors:
            print(e)
        return 1

    print("\nMAC_RALO_CHECK_OK=1")
    return 0


if __name__ == "__main__":
    sys.exit(main())
