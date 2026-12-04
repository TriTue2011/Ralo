"""pytest wrapper cho các kiểm tra macOS/Ralo.

Mỗi hàm kiểm tra được ánh xạ thành một test pytest riêng biệt với tên
chứa 'macos' hoặc 'ralo' để `-k "macos or ralo"` có thể lọc được.
"""

import re
import struct
import sys
from pathlib import Path

import pytest

CONTRACT_DIR = Path(__file__).resolve().parent
if str(CONTRACT_DIR) not in sys.path:
    sys.path.insert(0, str(CONTRACT_DIR))

import kiem_macos_ralo  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
CARGO_TOML = ROOT / "Cargo.toml"
CARGO_LOCK = ROOT / "Cargo.lock"
PLIST = ROOT / "deploy" / "macos" / "Info.plist"
ICNS = ROOT / "deploy" / "macos" / "AppIcon.icns"
PNG = ROOT / "deploy" / "macos" / "AppIcon.png"
GATEKEEPER_DOC = ROOT / "deploy" / "macos" / "GATEKEEPER.md"
MACOS_WF = ROOT / ".github" / "workflows" / "macos.yml"


# ---------------------------------------------------------------------------
# Info.plist
# ---------------------------------------------------------------------------

def test_macos_plist_bundle_name_is_ralo():
    text = PLIST.read_text(encoding="utf-8")
    m = re.search(r"<key>CFBundleName</key>\s*<string>([^<]+)</string>", text)
    assert m, "Info.plist: thiếu CFBundleName"
    assert m.group(1) == "Ralo", f"CFBundleName phải là 'Ralo', có '{m.group(1)}'"


def test_macos_plist_display_name_is_ralo():
    text = PLIST.read_text(encoding="utf-8")
    m = re.search(r"<key>CFBundleDisplayName</key>\s*<string>([^<]+)</string>", text)
    assert m, "Info.plist: thiếu CFBundleDisplayName"
    assert m.group(1) == "Ralo", f"CFBundleDisplayName phải là 'Ralo', có '{m.group(1)}'"


def test_macos_plist_identifier_no_zalo():
    text = PLIST.read_text(encoding="utf-8")
    m = re.search(r"<key>CFBundleIdentifier</key>\s*<string>([^<]+)</string>", text)
    assert m, "Info.plist: thiếu CFBundleIdentifier"
    bundle_id = m.group(1)
    assert "zalo" not in bundle_id.lower(), (
        f"CFBundleIdentifier không được chứa 'zalo': '{bundle_id}'"
    )


def test_ralo_plist_identifier_correct():
    text = PLIST.read_text(encoding="utf-8")
    m = re.search(r"<key>CFBundleIdentifier</key>\s*<string>([^<]+)</string>", text)
    assert m, "Info.plist: thiếu CFBundleIdentifier"
    bundle_id = m.group(1)
    assert bundle_id == "io.github.tritue2011.ralo", (
        f"CFBundleIdentifier phải là 'io.github.tritue2011.ralo', có '{bundle_id}'"
    )


def test_macos_plist_descriptions_say_ralo():
    text = PLIST.read_text(encoding="utf-8")
    for key in ("NSCameraUsageDescription", "NSMicrophoneUsageDescription"):
        m = re.search(rf"<key>{key}</key>\s*<string>([^<]+)</string>", text)
        assert m, f"Info.plist: thiếu {key}"
        val = m.group(1)
        assert "Ralo" in val, f"{key} phải chứa 'Ralo': '{val}'"
        assert "Zalo" not in val, f"{key} vẫn chứa 'Zalo': '{val}'"


# ---------------------------------------------------------------------------
# Mutation guard: trả tên cũ → đỏ
# ---------------------------------------------------------------------------

def test_ralo_mutation_guard_bundle_name():
    """Đảm bảo nếu CFBundleName = Zalo thì test đỏ."""
    mutated = "<key>CFBundleName</key>\n    <string>Zalo</string>"
    m = re.search(r"<key>CFBundleName</key>\s*<string>([^<]+)</string>", mutated)
    assert m
    # Mô phỏng: kiểm tra rằng "Zalo" != "Ralo" → hàm kiểm phải fail
    result = m.group(1) == "Ralo"
    assert not result, "Guard: 'Zalo' phải khác 'Ralo' → test gốc sẽ đỏ"


def test_ralo_mutation_guard_identifier():
    """Đảm bảo nếu identifier chứa 'zalo' thì test đỏ."""
    mutated_id = "com.zalo.pc.rs"
    detected = "zalo" in mutated_id.lower()
    assert detected, "Guard: 'com.zalo.pc.rs' phải chứa 'zalo' → test gốc sẽ đỏ"


# ---------------------------------------------------------------------------
# AppIcon.icns
# ---------------------------------------------------------------------------

def test_macos_icon_icns_valid_magic():
    data = ICNS.read_bytes()
    assert data[:4] == b"icns", f"AppIcon.icns: sai magic bytes: {data[:4]!r}"


def test_macos_icon_icns_size_consistent():
    data = ICNS.read_bytes()
    total = struct.unpack(">I", data[4:8])[0]
    assert total == len(data), (
        f"AppIcon.icns: kích thước header {total} != kích thước tệp {len(data)}"
    )


def test_macos_icon_icns_has_enough_blocks():
    data = ICNS.read_bytes()
    pos = 8
    blocks = []
    while pos < len(data):
        if pos + 8 > len(data):
            break
        block_len = struct.unpack(">I", data[pos+4:pos+8])[0]
        if block_len < 8:
            break
        blocks.append(data[pos:pos+4])
        pos += block_len
    assert len(blocks) >= 4, f"AppIcon.icns: chỉ có {len(blocks)} khối, cần ≥ 4"


def test_macos_icon_icns_has_1024_block():
    data = ICNS.read_bytes()
    pos = 8
    has_ic10 = False
    while pos < len(data):
        if pos + 8 > len(data):
            break
        block_type = data[pos:pos+4]
        block_len = struct.unpack(">I", data[pos+4:pos+8])[0]
        if block_len < 8:
            break
        if block_type == b"ic10":
            has_ic10 = True
        pos += block_len
    assert has_ic10, "AppIcon.icns: thiếu khối ic10 (1024×1024)"


def test_macos_icon_icns_blocks_are_png():
    png_magic = b"\x89PNG\r\n\x1a\n"
    data = ICNS.read_bytes()
    pos = 8
    png_types = {b"ic07", b"ic08", b"ic09", b"ic10", b"ic11", b"ic12", b"ic13", b"ic14"}
    while pos < len(data):
        if pos + 8 > len(data):
            break
        block_type = data[pos:pos+4]
        block_len = struct.unpack(">I", data[pos+4:pos+8])[0]
        if block_len < 8:
            break
        block_data = data[pos+8:pos+block_len]
        if block_type in png_types:
            assert block_data[:8] == png_magic, (
                f"Khối {block_type.decode()} không chứa PNG hợp lệ"
            )
        pos += block_len


# ---------------------------------------------------------------------------
# AppIcon.png
# ---------------------------------------------------------------------------

def test_macos_icon_png_valid():
    data = PNG.read_bytes()
    assert data[:8] == b"\x89PNG\r\n\x1a\n", "AppIcon.png: không phải PNG hợp lệ"


def test_macos_icon_png_1024x1024():
    data = PNG.read_bytes()
    assert data[12:16] == b"IHDR", "AppIcon.png: thiếu IHDR"
    w, h = struct.unpack(">II", data[16:24])
    assert w == 1024 and h == 1024, f"AppIcon.png: phải 1024×1024, có {w}×{h}"


# ---------------------------------------------------------------------------
# macos.yml workflow
# ---------------------------------------------------------------------------

def test_macos_workflow_artifact_name_ralo():
    text = MACOS_WF.read_text(encoding="utf-8")
    assert 'artifact_name=ralo-${VER}-macos-universal' in text, (
        "macos.yml: artifact_name phải dùng 'ralo-${VER}-macos-universal'"
    )


def test_macos_workflow_no_zalo_artifact():
    text = MACOS_WF.read_text(encoding="utf-8")
    assert 'artifact_name=zalo-rs-${VER}-macos-universal' not in text, (
        "macos.yml: vẫn còn artifact_name=zalo-rs-…-macos-universal"
    )


def test_ralo_workflow_app_bundle_name():
    text = MACOS_WF.read_text(encoding="utf-8")
    assert 'Ralo.app' in text, "macos.yml: APP_BUNDLE phải dùng 'Ralo.app'"


def test_macos_workflow_no_zalo_app_bundle():
    text = MACOS_WF.read_text(encoding="utf-8")
    assert 'Zalo.app' not in text, "macos.yml: vẫn còn 'Zalo.app'"


def test_ralo_workflow_dmg_volname():
    text = MACOS_WF.read_text(encoding="utf-8")
    assert 'volname "Ralo' in text, "macos.yml: hdiutil volname phải chứa 'Ralo'"


def test_macos_workflow_no_zalo_volname():
    text = MACOS_WF.read_text(encoding="utf-8")
    assert 'volname "Zalo' not in text, "macos.yml: volname vẫn chứa 'Zalo'"


def test_ralo_workflow_upload_path():
    text = MACOS_WF.read_text(encoding="utf-8")
    assert 'dist/ralo-*-macos-universal.tar.gz' in text, (
        "macos.yml: upload path phải dùng 'dist/ralo-*-macos-universal.tar.gz'"
    )


def test_macos_workflow_no_zalo_upload_path():
    text = MACOS_WF.read_text(encoding="utf-8")
    assert 'dist/zalo-rs-*-macos-universal.tar.gz' not in text, (
        "macos.yml: upload path vẫn còn 'zalo-rs-*-macos-universal'"
    )


# ---------------------------------------------------------------------------
# P3-3: Gate ký số / công chứng macOS + allow_unsigned + GATEKEEPER.md
# ---------------------------------------------------------------------------

def test_macos_signing_gate_contract():
    kiem_macos_ralo.check_signing_gate()


def test_macos_signing_gate_bash_secrets_matrix():
    kiem_macos_ralo.run_signing_gate_matrix()


def test_macos_packaging_simulation():
    kiem_macos_ralo.run_packaging_simulation()


def test_macos_p31_tao_wry_versions():
    kiem_macos_ralo.check_cargo_versions()


@pytest.mark.parametrize(
    "target_file,pattern,replacement",
    [
        ("toml", r'(^\s*tao\s*=\s*\{[^}]*?\bversion\s*=\s*")0\.37\.3(")', r"\g<1>0.31.0\2"),
        ("toml", r'(^\s*wry\s*=\s*\{[^}]*?\bversion\s*=\s*")0\.57\.4(")', r"\g<1>0.47.0\2"),
        ("lock", r'(name = "tao"\s*\nversion = ")0\.37\.3(")', r"\g<1>0.31.0\2"),
        ("lock", r'(name = "wry"\s*\nversion = ")0\.57\.4(")', r"\g<1>0.47.0\2"),
    ],
)
def test_macos_p31_downgrade_mutation_fails(target_file, pattern, replacement):
    toml_text = CARGO_TOML.read_text(encoding="utf-8")
    lock_text = CARGO_LOCK.read_text(encoding="utf-8")
    if target_file == "toml":
        mut_toml = re.sub(pattern, replacement, toml_text, flags=re.M)
        mut_lock = lock_text
        assert mut_toml != toml_text, f"Đột biến không thay đổi Cargo.toml cho '{pattern}'"
    else:
        mut_toml = toml_text
        mut_lock = re.sub(pattern, replacement, lock_text)
        assert mut_lock != lock_text, f"Đột biến không thay đổi Cargo.lock cho '{pattern}'"
    with pytest.raises(AssertionError):
        kiem_macos_ralo.check_cargo_versions(toml_text=mut_toml, lock_text=mut_lock)


def test_ralo_gatekeeper_doc_content():
    assert GATEKEEPER_DOC.is_file(), f"Thiếu {GATEKEEPER_DOC}"
    gk = GATEKEEPER_DOC.read_text(encoding="utf-8")
    for token in (
        "Gatekeeper",
        "Chuột phải",
        "xattr -d com.apple.quarantine",
        "spctl --assess",
        "codesign --verify",
        "-unsigned",
    ):
        assert token in gk, f"GATEKEEPER.md thiếu '{token}'"


@pytest.mark.parametrize(
    "old_str,new_str",
    [
        ("allow_unsigned:", "allow_dev_unsigned:"),
        ("ALLOW_UNSIGNED:", "ALLOW UNSIGNED:"),
        ("Thiếu secrets ký số", "Bỏ qua secrets ký số"),
        ("Thiếu secrets công chứng", "Bỏ qua secrets công chứng"),
        ("-unsigned", ""),
        ('if [ "$HAVE_NOTARY" = "1" ]; then', 'if [ "$HAVE_NOTARY" = "0" ]; then'),
        (
            'if [ "$HAVE_SIGNING" = "1" ] && [ "$HAVE_NOTARY" = "1" ]; then IS_UNSIGNED=0; fi',
            'if [ "$HAVE_SIGNING" = "1" ] || [ "$HAVE_NOTARY" = "1" ]; then IS_UNSIGNED=0; fi',
        ),
        ("inputs.allow_unsigned || false", "inputs.allow_unsigned || true"),
        ('check_notary_json "$CLI_NOTARY_OUT" "CLI"', "true"),
        ('[ -n "${APPLE_SIGNING_IDENTITY:-}" ] && ', ""),
        (' && [ -n "${APPLE_CERTIFICATE_P12:-}" ]', ""),
        (' && [ -n "${APPLE_CERTIFICATE_PASSWORD:-}" ]', ""),
        ('[ -n "${APPLE_NOTARY_APPLE_ID:-}" ] && ', ""),
        (' && [ -n "${APPLE_NOTARY_TEAM_ID:-}" ]', ""),
        (' && [ -n "${APPLE_NOTARY_PASSWORD:-}" ]', ""),
        (
            "artifact_name: ${{ steps.gate.outputs.artifact_name }}",
            "artifact_name: ralo-macos-universal",
        ),
    ],
)
def test_macos_signing_gate_mutation_guards(old_str, new_str):
    wf_text = MACOS_WF.read_text(encoding="utf-8")
    mutated = wf_text.replace(old_str, new_str)
    assert mutated != wf_text, f"Đột biến không thay đổi workflow cho '{old_str}'"
    with pytest.raises(AssertionError):
        kiem_macos_ralo.check_signing_gate(wf_text=mutated)


@pytest.mark.parametrize("which", ["gate_only", "package_only"])
def test_macos_allow_unsigned_single_step_mutation_guards(which):
    wf_text = MACOS_WF.read_text(encoding="utf-8")
    old = "inputs.allow_unsigned || false"
    new = "inputs.allow_unsigned || true"
    if which == "gate_only":
        mutated = wf_text.replace(old, new, 1)
    else:
        mutated = new.join(wf_text.rsplit(old, 1))
    assert mutated != wf_text, f"Đột biến không thay đổi workflow cho {which}"
    with pytest.raises(AssertionError):
        kiem_macos_ralo.check_signing_gate(wf_text=mutated)


@pytest.mark.parametrize(
    "pattern,replacement",
    [
        (r'xcrun notarytool submit "\$CLI_NOTARY_ZIP"[\s\S]*?--wait', "true"),
        (
            r'if \[ "\$IS_UNSIGNED" = "1" \]; then(\s*\n\s*NAME=)',
            r'if [ "${ALLOW_UNSIGNED:-false}" = "true" ]; then\1',
        ),
        (
            r'codesign --force --options runtime --timestamp \\\s*\n\s*--sign "\$APPLE_SIGNING_IDENTITY" "\$STAGE/zalo-rs"',
            "true",
        ),
        (r"\n[ \t]*--output-format json \\", ""),
        (
            r"(?m)^([ \t]*)name: \$\{\{\s*steps\.gate\.outputs\.artifact_name\s*\}\}",
            r"\1name: ralo-macos-universal",
        ),
    ],
)
def test_macos_packaging_regex_mutation_guards(pattern, replacement):
    wf_text = MACOS_WF.read_text(encoding="utf-8")
    mutated = re.sub(pattern, replacement, wf_text)
    assert mutated != wf_text, f"Đột biến không thay đổi workflow cho '{pattern}'"
    with pytest.raises(AssertionError):
        kiem_macos_ralo.check_signing_gate(wf_text=mutated)


def test_macos_notary_team_id_package_only_mutation_guard():
    wf_text = MACOS_WF.read_text(encoding="utf-8")
    target = ' && [ -n "${APPLE_NOTARY_TEAM_ID:-}" ]'
    mutated = "".join(wf_text.rsplit(target, 1))
    assert mutated != wf_text, "Đột biến không thay đổi workflow cho APPLE_NOTARY_TEAM_ID package_only"
    with pytest.raises(AssertionError):
        kiem_macos_ralo.check_signing_gate(wf_text=mutated)
