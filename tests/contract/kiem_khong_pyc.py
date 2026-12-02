#!/usr/bin/env python3
"""Kiểm cây git không còn tệp .pyc / __pycache__ được đưa vào nhánh.

Lý do: tệp .pyc là nhị phân biên dịch, metadata co_filename còn chứa đường
dẫn tuyệt đối của worktree khác, và .gitignore (dù đã có *.pyc) không loại
được tệp đã được đưa vào nhánh trước đó. Kiểm này chặn việc đưa lại .pyc
vào cây ở mọi lần chạy CI.

Chạy: python3 tests/contract/kiem_khong_pyc.py  (mã 0 = đạt)
"""

import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def tracked_files() -> list[str]:
    result = subprocess.run(
        ["git", "-C", str(ROOT), "ls-files"],
        capture_output=True, text=True, check=False,
    )
    assert result.returncode == 0, f"git ls-files lỗi: {result.stderr.strip()}"
    return [line for line in result.stdout.splitlines() if line]


def main() -> int:
    files = tracked_files()
    pyc = [path for path in files if path.endswith(".pyc")]
    cache = [path for path in files if "__pycache__/" in path]
    sep = ", "
    assert not pyc, f"cây còn {len(pyc)} tệp .pyc được đưa vào nhánh: {sep.join(pyc[:10])}"
    assert not cache, f"cây còn {len(cache)} tệp trong __pycache__: {sep.join(cache[:10])}"
    print(f"KHONG_PYC_OK=1; TRACKED_FILES={len(files)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
