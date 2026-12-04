"""Chốt các lỗi macOS đã sửa đêm 03→04/12 (H1, A2, M9, B1–B4, D1, M7): kiểm tĩnh + chạy thật phần shell của cổng ký.
Phần Rust chỉ-macOS (macos_app.rs) chưa biên dịch được trên Linux — các kiểm ở đây là hàng rào chống tái phạm, không thay cho cargo check trên macOS."""
import os
import re
import subprocess
import unittest
from pathlib import Path

GOC = Path(__file__).resolve().parents[1]


def doc(ten: str) -> str:
    return (GOC / ten).read_text(encoding="utf-8")


def bo_test(ma: str) -> str:
    """Bỏ mô-đun #[cfg(test)] cuối tệp (mã chạy thật không được dính các mẫu này, test thì được)."""
    m = re.search(r"\n#\[cfg\(test\)\]\s*\nmod tests\b", ma)
    return ma[: m.start()] if m else ma


def bo_dong_chu_thich(ma: str) -> str:
    return "\n".join(d for d in ma.splitlines() if not d.lstrip().startswith("//"))


def rust_san_xuat():
    for p in sorted((GOC / "src").rglob("*.rs")):
        if p.name.endswith("_tests.rs"):
            continue
        yield p.relative_to(GOC).as_posix(), bo_dong_chu_thich(bo_test(p.read_text(encoding="utf-8")))


class LopLoiDuongDanFdVaFfmpeg(unittest.TestCase):
    def test_proc_self_fd_chi_nam_trong_mot_ham(self):
        # B1: macOS không có /proc. Mọi chỗ cần «đường dẫn thật của fd» phải đi qua src/fd_path.rs.
        sai = [t for t, ma in rust_san_xuat() if "/proc/self/fd" in ma and t != "src/fd_path.rs"]
        self.assertEqual(sai, [], f"còn dùng /proc/self/fd ngoài fd_path.rs: {sai}")
        self.assertIn("F_GETPATH", doc("src/fd_path.rs"))

    def test_khong_goi_ffmpeg_ffprobe_tran_hoac_doc_bien_ffmpeg_bin_ngoai_bo_tim(self):
        # B2/B3: .app mở từ Finder có PATH rút gọn; chỉ video.rs (ffmpeg_bin/ffprobe_bin) được biết tên nhị phân và FFMPEG_BIN.
        mau = re.compile(r'Command::new\(\s*"ff(?:mpeg|probe)"\s*\)|OsString::from\(\s*"ff(?:mpeg|probe)"\s*\)|OsStr::new\(\s*"ff(?:mpeg|probe)"\s*\)|var_os\(\s*"FFMPEG_BIN"\s*\)|\brun\(\s*"ff(?:mpeg|probe)"')
        sai = [t for t, ma in rust_san_xuat() if t != "src/calls/video.rs" and mau.search(ma)]
        self.assertEqual(sai, [], f"gọi ffmpeg/ffprobe không qua ffmpeg_bin()/ffprobe_bin(): {sai}")
        self.assertIn("calls::video::ffmpeg_bin()", doc("src/zalo/voice.rs"))
        probe = doc("src/zalo/file_probe.rs")
        self.assertIn("ffprobe_bin()", probe)
        self.assertIn("ffmpeg_bin()", probe)

    def test_stdin_tep_duoc_tua_ve_dau_truoc_khi_giao_cho_tien_trinh_con(self):
        # macOS: /dev/fd/0 là dup nên chia sẻ offset giữa các bản try_clone.
        self.assertIn("fd_path::rewind", doc("src/zalo/file_probe.rs"))
        self.assertIn("fd_path::rewind", doc("src/calls/source.rs"))

    def test_bundle_macos_co_ffprobe(self):
        w = doc(".github/workflows/macos.yml")
        for can in ("--enable-ffprobe", "make -j\"$NCPU\" ffmpeg ffprobe", "dist/universal/ffprobe",
                    "Contents/MacOS/ffprobe"):
            self.assertIn(can, w, f"macos.yml thiếu {can}")
        self.assertRegex(w, r"lipo\s+-create\s+\\\s*\n\s*\"\$WORK/build-arm64/ffprobe\"")
        self.assertRegex(w, r'--sign "\$APPLE_SIGNING_IDENTITY" "\$APP_BUNDLE/Contents/MacOS/ffprobe"')
        self.assertRegex(w, r"--sign - \"\$APP_BUNDLE/Contents/MacOS/ffprobe\"")
        # Cache chỉ có ffmpeg thì lần trúng cache sau đó thiếu ffprobe → `cp` hỏng; khoá cache phải đổi và chứa cả hai tệp.
        self.assertNotIn('FFMPEG_CONFIG_REV: "lgpl-vt-v1"', w)
        self.assertRegex(w, r"path: \|\s*\n\s*dist/universal/ffmpeg\s*\n\s*dist/universal/ffprobe")


class CongKyMacosKhongCanAppleDeveloper(unittest.TestCase):
    """04/12 (chủ máy: «dựng dmg không cần Apple Developer, dựng trên GitHub»): Release v0.2.19 đỏ vì cổng ký đòi secrets.
    Chạy thật khối shell BEGIN_MACOS_SIGNING_GATE — độc lập với tests/contract/kiem_macos_ralo.py."""

    KY = {"APPLE_SIGNING_IDENTITY": "id", "APPLE_CERTIFICATE_P12": "cDEy", "APPLE_CERTIFICATE_PASSWORD": "pw"}
    CC = {"APPLE_NOTARY_APPLE_ID": "a@b", "APPLE_NOTARY_TEAM_ID": "TEAM", "APPLE_NOTARY_PASSWORD": "pw"}

    @classmethod
    def setUpClass(cls):
        w = doc(".github/workflows/macos.yml")
        m = re.search(r"# BEGIN_MACOS_SIGNING_GATE\n([\s\S]*?)# END_MACOS_SIGNING_GATE", w)
        assert m, "macos.yml thiếu khối BEGIN_MACOS_SIGNING_GATE"
        cls.gate = "\n".join(d.strip() for d in m.group(1).splitlines()) + '\necho "TEN=$ARTIFACT_NAME"\n'

    def chay(self, **env):
        r = subprocess.run(["/bin/bash", "-euo", "pipefail", "-c", self.gate],
                           env={"PATH": os.environ.get("PATH", "/usr/bin:/bin"), "VER": "0.2.19", **env},
                           capture_output=True, text=True, check=False)
        return r.returncode, r.stdout + r.stderr

    def test_khong_secret_nao_thi_dung_ban_unsigned_khong_fail(self):
        for allow in ("false", "true", ""):
            rc, out = self.chay(ALLOW_UNSIGNED=allow)
            self.assertEqual(rc, 0, out)
            self.assertIn("TEN=ralo-0.2.19-macos-universal-unsigned\n", out)
            self.assertIn("::warning::", out)

    def test_du_ky_va_cong_chung_thi_ten_chinh_thuc(self):
        rc, out = self.chay(**self.KY, **self.CC)
        self.assertEqual(rc, 0, out)
        self.assertIn("TEN=ralo-0.2.19-macos-universal\n", out)
        self.assertNotIn("::warning::", out)

    def test_ky_ma_khong_cong_chung_van_dung_nhung_unsigned(self):
        rc, out = self.chay(**self.KY)
        self.assertEqual(rc, 0, out)
        self.assertIn("TEN=ralo-0.2.19-macos-universal-unsigned\n", out)
        self.assertIn("::warning::", out)

    def test_cau_hinh_do_dang_thi_fail(self):
        do_dang = {
            "thiếu 1 secret ký": {k: v for k, v in self.KY.items() if k != "APPLE_CERTIFICATE_PASSWORD"},
            "chỉ 1 secret ký": {"APPLE_SIGNING_IDENTITY": "id"},
            "đủ ký, thiếu 1 công chứng": {**self.KY, "APPLE_NOTARY_APPLE_ID": "a@b", "APPLE_NOTARY_TEAM_ID": "TEAM"},
            "công chứng mà không ký": dict(self.CC),
            "chỉ 1 secret công chứng": {"APPLE_NOTARY_PASSWORD": "pw"},
        }
        for ten, env in do_dang.items():
            for allow in ("false", "true"):
                with self.subTest(ten=ten, allow=allow):
                    rc, out = self.chay(ALLOW_UNSIGNED=allow, **env)
                    self.assertNotEqual(rc, 0, out)
                    self.assertIn("::error::", out)
                    self.assertNotIn("TEN=", out)


class MacosAppRust(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.app = bo_dong_chu_thich(bo_test(doc("src/bin/macos_app.rs")))

    def test_h1_match_drag_drop_co_nhanh_mac_dinh(self):
        i = self.app.index("DragDropEvent::Drop { paths, .. }")
        cuoi = self.app.index(".with_navigation_handler", i)
        self.assertRegex(self.app[i:cuoi], r"_\s*=>\s*false")

    def test_a2_handler_focus_la_future(self):
        self.assertRegex(self.app, r'"/__mac/focus",\s*axum::routing::post\(move \|\| async move \{')

    def test_m9_goc_toa_do_la_man_hinh_chinh(self):
        self.assertNotIn("max_top", self.app)
        self.assertIn("fn work_areas_from_cocoa(primary_height: f64", self.app)
        self.assertIn("primary.frame().size.height", self.app)

    def test_b4_menu_edit_co_du_muc_chuan(self):
        i = self.app.index('Submenu::with_items(\n        "Edit"')
        khoi = self.app[i:self.app.index(".map_err", i)]
        for muc in ("undo", "redo", "cut", "copy", "paste", "select_all"):
            self.assertIn(f"PredefinedMenuItem::{muc}(None)", khoi)

    def test_d1_khong_launchctl_load_unload(self):
        self.assertNotRegex(self.app, r'Command::new\("launchctl"\)')
        self.assertNotRegex(self.app, r'\.arg\("(?:un)?load"\)')


if __name__ == "__main__":
    unittest.main()
