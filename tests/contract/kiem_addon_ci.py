#!/usr/bin/env python3
"""Kiểm cấu trúc add-on Home Assistant, Dockerfile, tài liệu và GitHub Actions."""

from pathlib import Path
import re
import struct
import sys
import yaml


ROOT = Path(__file__).resolve().parents[2]
EXPECTED_WORKFLOWS = {"addon.yml", "auto-release.yml", "ci.yml", "image.yml", "macos.yml", "release.yml"}


class UniqueKeyLoader(yaml.SafeLoader):
    """YAML loader từ chối khoá trùng lặp trong cùng mapping."""


def _construct_mapping(loader, node, deep=False):
    seen = set()
    for key_node, _ in node.value:
        key = loader.construct_object(key_node, deep=deep)
        if key in seen:
            raise yaml.constructor.ConstructorError(
                "while constructing a mapping",
                node.start_mark,
                f"found duplicate key {key!r}",
                key_node.start_mark,
            )
        seen.add(key)
    return super(UniqueKeyLoader, loader).construct_mapping(node, deep=deep)


UniqueKeyLoader.add_constructor(
    yaml.resolver.BaseResolver.DEFAULT_MAPPING_TAG,
    _construct_mapping,
)


def parse_cargo_version() -> str:
    text = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    match = re.search(r'^\[package\][\s\S]*?^version\s*=\s*"([^"]+)"', text, re.M)
    assert match, "Không tìm thấy version trong Cargo.toml"
    return match.group(1)


def read_yaml_checked(path: Path):
    text = path.read_text(encoding="utf-8")
    assert text.endswith("\n"), f"{path.relative_to(ROOT)} thiếu ký tự xuống dòng cuối tệp"
    assert not text.endswith("\n\n"), f"{path.relative_to(ROOT)} dư dòng trống cuối tệp"
    for lineno, line in enumerate(text.splitlines(), 1):
        assert "\t" not in line, f"{path.relative_to(ROOT)}:{lineno} chứa ký tự tab"
        assert line == line.rstrip(" \t"), f"{path.relative_to(ROOT)}:{lineno} có khoảng trắng cuối dòng"
        assert len(line) <= 160, f"{path.relative_to(ROOT)}:{lineno} dài {len(line)} > 160 ký tự"
    return yaml.load(text, Loader=UniqueKeyLoader)


def read_png_size(path: Path) -> tuple[int, int]:
    data = path.read_bytes()
    assert data[:8] == b"\x89PNG\r\n\x1a\n", f"{path.relative_to(ROOT)} không phải PNG hợp lệ"
    assert data[12:16] == b"IHDR", f"{path.relative_to(ROOT)} thiếu header IHDR"
    width, height = struct.unpack(">II", data[16:24])
    return width, height


def check_repository(repo_path: Path) -> None:
    data = read_yaml_checked(repo_path)
    assert isinstance(data, dict), "repository.yaml phải là mapping"
    for key in ("name", "url", "maintainer"):
        val = data.get(key)
        assert isinstance(val, str) and val.strip(), f"repository.yaml thiếu trường {key}"


def check_addon(cargo_ver: str, src_vars: set[str]) -> dict:
    addon_dir = ROOT / "addon" / "zalo-rs"
    cfg = read_yaml_checked(addon_dir / "config.yaml")
    assert isinstance(cfg, dict), "addon/zalo-rs/config.yaml phải là mapping"
    required = ("name", "description", "version", "slug", "arch", "image", "ports", "map", "options", "schema")
    for key in required:
        assert key in cfg, f"addon/zalo-rs/config.yaml thiếu {key}"

    assert str(cfg["version"]) == cargo_ver, f"addon version {cfg['version']} != Cargo.toml {cargo_ver}"
    assert re.fullmatch(r"[a-z0-9_]+", cfg["slug"]), f"slug không hợp lệ: {cfg['slug']}"
    assert {"amd64", "aarch64"}.issubset(set(cfg["arch"])), f"arch thiếu amd64/aarch64: {cfg['arch']}"
    assert cfg["image"] == "ghcr.io/tritue2011/zalo-rs-loader", f"image không khớp: {cfg['image']}"
    assert "8080/tcp" in cfg["ports"], "ports thiếu 8080/tcp"
    map_entries = {str(item).split(":", 1)[0] for item in cfg["map"]}
    assert "data" in map_entries, f"map thiếu data: {cfg['map']}"

    options = cfg["options"]
    schema = cfg["schema"]
    assert isinstance(options, dict) and isinstance(schema, dict)
    assert set(options.keys()) == set(schema.keys()), (
        f"options và schema lệch khoá: {set(options) ^ set(schema)}"
    )
    assert options.get("github_token") == "", "options.github_token phải mặc định chuỗi rỗng"
    assert schema.get("github_token") == "password(20,255)", (
        f"schema.github_token phải là password(20,255): {schema.get('github_token')}"
    )
    assert options.get("app_version") == "", "options.app_version phải mặc định chuỗi rỗng"
    assert schema.get("app_version") == "str?", f"schema.app_version phải là str?: {schema.get('app_version')}"
    loader_only_opts = {"github_token", "app_version"}

    entrypoint_text = (ROOT / "docker" / "entrypoint.sh").read_text(encoding="utf-8")
    mapped = {}
    for opt, env_var in re.findall(r'set_(?:str|bool)_opt\s+"([a-z0-9_]+)"\s+"(ZALO_PC_[A-Z0-9_]+)"', entrypoint_text):
        mapped[opt] = env_var
    if 'has("p2p")' in entrypoint_text and "ZALO_PC_P2P" in entrypoint_text:
        mapped["p2p"] = "ZALO_PC_P2P"

    assert set(mapped.keys()) | loader_only_opts == set(options.keys()), (
        f"entrypoint.sh ánh xạ {set(mapped)} + loader {loader_only_opts} khác options {set(options)}"
    )
    exported_vars = set(re.findall(r'\b(ZALO_PC_[A-Z0-9_]+)\b', entrypoint_text)) - {"ZALO_PC_OPTIONS_FILE"}
    missing_in_src = exported_vars - src_vars
    assert not missing_in_src, f"entrypoint.sh dùng biến không có trong src/: {sorted(missing_in_src)}"

    readme_addon = (addon_dir / "README.md").read_text(encoding="utf-8")
    docs_addon = (addon_dir / "DOCS.md").read_text(encoding="utf-8")
    changelog_addon = (addon_dir / "CHANGELOG.md").read_text(encoding="utf-8")
    assert len(readme_addon.strip()) > 50, "addon/zalo-rs/README.md quá ngắn hoặc rỗng"
    assert len(docs_addon.strip()) > 100, "addon/zalo-rs/DOCS.md quá ngắn hoặc rỗng"
    assert len(changelog_addon.strip()) > 50, "addon/zalo-rs/CHANGELOG.md quá ngắn hoặc rỗng"
    for opt in loader_only_opts:
        assert f"`{opt}`" in docs_addon, f"DOCS.md thiếu mô tả tuỳ chọn {opt}"
    for opt, env_var in mapped.items():
        assert f"`{opt}`" in docs_addon, f"DOCS.md thiếu mô tả tuỳ chọn {opt}"
        assert f"`{env_var}`" in docs_addon, f"DOCS.md thiếu biến môi trường {env_var}"

    assert read_png_size(addon_dir / "icon.png") == (128, 128), "icon.png phải có kích thước 128x128"
    assert read_png_size(addon_dir / "logo.png") == (256, 128), "logo.png phải có kích thước 256x128"
    return cfg


def check_root_readme(src_vars: set[str]) -> None:
    readme_vars = set(re.findall(r"ZALO_PC_[A-Z0-9_]+", (ROOT / "README.md").read_text(encoding="utf-8")))
    unknown = readme_vars - src_vars
    assert not unknown, f"README.md nhắc biến ZALO_PC_* không có trong src/: {sorted(unknown)}"


def check_dockerfile() -> None:
    text = (ROOT / "Dockerfile").read_text(encoding="utf-8")
    stages = re.findall(r"^FROM\s+\S+(?:\s+AS\s+(\S+))?", text, re.M)
    assert len(stages) >= 2, f"Dockerfile phải là multi-stage, thấy {len(stages)} stage"
    # Tiến trình CUỐI CÙNG phải KHÔNG chạy bằng root. Hai cách được chấp nhận: (1) lệnh USER không phải root; (2) như bản Python — khởi động bằng root
    # để chown thư mục dữ liệu (ổ gắn từ máy chủ, options.json của add-on) rồi entrypoint HẠ QUYỀN bằng setpriv xuống uid không phải 0 trước khi exec.
    user_matches = re.findall(r"^USER\s+(\S+)", text, re.M)
    if user_matches:
        assert user_matches[-1].split(":")[0] not in ("root", "0"), f"USER cuối cùng vẫn là root: {user_matches[-1]}"
    else:
        entry = (ROOT / "docker" / "entrypoint.sh").read_text(encoding="utf-8")
        drop = re.search(r"exec\s+setpriv\s+--reuid=(\d+)\s+--regid=(\d+)\s+--clear-groups\b", entry)
        assert drop, "Dockerfile không có USER và entrypoint không hạ quyền bằng setpriv --reuid/--regid/--clear-groups"
        assert int(drop.group(1)) != 0 and int(drop.group(2)) != 0, "entrypoint hạ quyền xuống uid/gid 0"
        assert "util-linux" in text, "Dockerfile phải cài util-linux (có setpriv) để entrypoint hạ quyền"
    assert re.search(r"^VOLUME\b", text, re.M), "Dockerfile thiếu VOLUME"
    assert re.search(r"^EXPOSE\s+8080\b", text, re.M), "Dockerfile thiếu EXPOSE 8080"
    assert re.search(r"^HEALTHCHECK\b", text, re.M), "Dockerfile thiếu HEALTHCHECK"
    for pkg in ("ffmpeg", "libopus0"):
        assert pkg in text, f"Dockerfile runtime thiếu gói {pkg}"


def _walk_steps(node):
    if isinstance(node, dict):
        if "steps" in node and isinstance(node["steps"], list):
            for step in node["steps"]:
                yield step
        for val in node.values():
            yield from _walk_steps(val)
    elif isinstance(node, list):
        for item in node:
            yield from _walk_steps(item)


def check_workflows() -> list[Path]:
    wf_dir = ROOT / ".github" / "workflows"
    files = sorted(wf_dir.glob("*.yml"))
    names = {p.name for p in files}
    assert names == EXPECTED_WORKFLOWS, f"Danh sách workflow {names} khác kỳ vọng {EXPECTED_WORKFLOWS}"

    pin_re = re.compile(r"^[^@]+@(?:v[0-9]+|[0-9a-f]{40})$")
    inject_re = re.compile(r"\$\{\{\s*(?:github\.event\.inputs\.|inputs\.)")

    for wf in files:
        data = read_yaml_checked(wf)
        assert isinstance(data, dict), f"{wf.name} phải là mapping YAML"
        assert "permissions" in data, f"{wf.name} thiếu permissions tối thiểu ở mức workflow"
        assert data["permissions"] != "write-all", f"{wf.name} không được dùng write-all"

        for job_name, job in (data.get("jobs") or {}).items():
            if isinstance(job, dict) and "permissions" in job:
                assert job["permissions"] != "write-all", f"{wf.name}:{job_name} dùng write-all"

        for step in _walk_steps(data):
            if not isinstance(step, dict):
                continue
            uses = step.get("uses")
            if isinstance(uses, str) and not uses.startswith("./"):
                assert pin_re.match(uses), f"{wf.name} có action chưa ghim thẻ chính/SHA: {uses}"
            run_cmd = step.get("run")
            if isinstance(run_cmd, str):
                assert not inject_re.search(run_cmd), (
                    f"{wf.name} nội suy trực tiếp inputs trong run: (nguy cơ script injection)"
                )
    return files


def check_no_internal_traces(targets: list[Path]) -> None:
    forbidden = [
        "".join(["172.", "16."]),
        "".join(["ha", "200"]),
        "".join(["/opt/", "claude-c2a"]),
        "".join(["/opt/", "zalo-rs-build"]),
        "".join(["tggw-", "build"]),
        "".join(["tham-khao-", "wf"]),
    ]
    pattern = re.compile("|".join(re.escape(item) for item in forbidden), re.IGNORECASE)
    for path in targets:
        if path.suffix == ".png":
            continue
        text = path.read_text(encoding="utf-8")
        match = pattern.search(text)
        assert not match, f"{path.relative_to(ROOT)} còn dấu vết nội bộ: {match.group(0)}"


def main() -> int:
    cargo_ver = parse_cargo_version()
    src_text = "\n".join(p.read_text(encoding="utf-8") for p in (ROOT / "src").rglob("*.rs"))
    src_vars = set(re.findall(r"ZALO_PC_[A-Z0-9_]+", src_text))

    check_repository(ROOT / "repository.yaml")
    check_addon(cargo_ver, src_vars)
    check_root_readme(src_vars)
    check_dockerfile()
    wf_files = check_workflows()

    scan_targets = [
        ROOT / "Dockerfile",
        ROOT / ".dockerignore",
        ROOT / "docker" / "entrypoint.sh",
        ROOT / "repository.yaml",
        *sorted((ROOT / "addon" / "zalo-rs").rglob("*")),
        *wf_files,
        Path(__file__).resolve(),
    ]
    check_no_internal_traces([p for p in scan_targets if p.is_file()])
    print(f"ADDON_CI_CHECK_OK=1; VERSION={cargo_ver}; WORKFLOWS={len(wf_files)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
