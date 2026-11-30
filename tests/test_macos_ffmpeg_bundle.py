"""Kiểm tra hợp đồng đóng gói FFmpeg macOS (workflow, NOTICE.md, Rust, WebUI)."""
import re
import unittest
from pathlib import Path

GOC = Path(__file__).resolve().parents[1]


def doc(ten: str) -> str:
    return (GOC / ten).read_text(encoding="utf-8")


def bo_binh_luan_shell(van_ban: str) -> str:
    dong_sach = []
    for dong in van_ban.splitlines():
        if dong.lstrip().startswith("#"):
            continue
        dong_sach.append(re.sub(r"\s+#.*$", "", dong))
    return re.sub(r"\\\s*\n", " ", "\n".join(dong_sach))


class MacosFfmpegBundleTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.workflow = doc(".github/workflows/macos.yml")
        cls.notice = doc("NOTICE.md")
        cls.video_rs = doc("src/calls/video.rs")
        cls.trace_rs = doc("src/calls/trace.rs")
        cls.service_rs = doc("src/calls/service.rs")
        cls.udp_rs = doc("src/calls/udp.rs")
        cls.js_files = {
            p: doc(p)
            for p in (
                "static/zalo/app.js",
                "static/zalo/call-video.js",
                "static/zalo/call.js",
            )
        }

    def test_workflow_yaml_hop_le(self):
        try:
            import yaml  # type: ignore
        except ImportError:
            yaml = None

        if yaml is not None:
            data = yaml.safe_load(self.workflow)
            self.assertIsInstance(data, dict)
            self.assertIn("jobs", data)
            self.assertIn("build", data["jobs"])
            steps = data["jobs"]["build"].get("steps")
            self.assertIsInstance(steps, list)
            self.assertGreater(len(steps), 0)
        else:
            for idx, dong in enumerate(self.workflow.splitlines(), 1):
                indent = dong[: len(dong) - len(dong.lstrip())]
                self.assertNotIn("\t", indent, f"Dòng {idx} macos.yml dùng tab để thụt lề")
            self.assertRegex(self.workflow, r"(?m)^name:")
            self.assertRegex(self.workflow, r"(?m)^on:")
            self.assertRegex(self.workflow, r"(?m)^jobs:")
            self.assertRegex(self.workflow, r"(?m)^\s+steps:")

    def test_workflow_co_ffmpeg_version_sha256_va_cache(self):
        m_ver = re.search(r"FFMPEG_VERSION\s*[:=]\s*[\"']?([0-9]+\.[0-9]+(?:\.[0-9]+)*)[\"']?", self.workflow)
        self.assertIsNotNone(m_ver, "Thiếu FFMPEG_VERSION hợp lệ trong .github/workflows/macos.yml")

        m_sha = re.search(r"FFMPEG_SHA256\s*[:=]\s*[\"']?([0-9a-fA-F]{64})[\"']?", self.workflow)
        self.assertIsNotNone(m_sha, "Thiếu FFMPEG_SHA256 (64 hex) trong .github/workflows/macos.yml")

        self.assertIn("actions/cache@v4", self.workflow)

    def test_workflow_co_hinh_ffmpeg_lgpl_va_co_du_co_can_thiet(self):
        sach = bo_binh_luan_shell(self.workflow)
        m_flags = re.search(r"COMMON_FLAGS=\(([\s\S]*?)\)", sach)
        self.assertIsNotNone(m_flags, "Thiếu khối COMMON_FLAGS dựng ffmpeg trong .github/workflows/macos.yml")
        m_cfg = re.search(r"configure\"?([\s\S]*?)make\b", sach)
        self.assertIsNotNone(m_cfg, "Thiếu lệnh ./configure dựng ffmpeg trong .github/workflows/macos.yml")
        co_dung = m_flags.group(1) + "\n" + m_cfg.group(1)

        for cam in ("--enable-gpl", "--enable-nonfree", "libx264"):
            self.assertNotIn(cam, co_dung, f"Không được phép dùng {cam} trong cờ dựng ffmpeg")

        bat_buoc = [
            "--enable-videotoolbox",
            "--enable-encoder=h264_videotoolbox",
            "--enable-decoder=h264",
            "--enable-decoder=hevc",
            "--enable-decoder=mjpeg",
            "--enable-encoder=mjpeg",
            "--enable-demuxer=image2pipe",
            "--enable-demuxer=mjpeg",
            "--enable-demuxer=h264",
            "--enable-demuxer=rawvideo",
            "--enable-protocol=pipe",
            "--enable-bsf=h264_metadata",
            "--disable-network",
            "--disable-doc",
            "--disable-programs",
            "--enable-ffmpeg",
        ]
        for co in bat_buoc:
            self.assertIn(co, co_dung, f"Thiếu cờ dựng ffmpeg {co}")

    def test_workflow_universal_bundle_codesign_va_smoke_test_ffmpeg(self):
        sach = bo_binh_luan_shell(self.workflow)
        self.assertIn("lipo", sach)
        self.assertRegex(sach, r"lipo\s+-create[^\n]*ffmpeg")
        self.assertRegex(
            sach,
            r"(?:Ralo\.app|\$APP_BUNDLE|\$\{APP_BUNDLE\})/Contents/MacOS/ffmpeg",
            "Thiếu đường dẫn đóng gói ffmpeg vào Ralo.app/Contents/MacOS/ffmpeg",
        )

        # Kiểm tra cả hai nhánh ký số: chứng chỉ Apple và ad-hoc (--sign -)
        self.assertRegex(
            sach,
            r'codesign[^\n]*--sign\s+"\$APPLE_SIGNING_IDENTITY"[^\n]*Contents/MacOS/ffmpeg',
            "Thiếu codesign bằng APPLE_SIGNING_IDENTITY cho Contents/MacOS/ffmpeg",
        )
        self.assertRegex(
            sach,
            r'codesign[^\n]*--sign\s+-[^\n]*Contents/MacOS/ffmpeg',
            "Thiếu codesign ad-hoc (--sign -) cho Contents/MacOS/ffmpeg",
        )

        # Kiểm tra kiểm chứng nhị phân universal ffmpeg (otool -L, lipo -archs, strings)
        self.assertRegex(sach, r"otool\s+-L[\s\S]*ffmpeg")
        self.assertRegex(sach, r"lipo\s+-archs[\s\S]*ffmpeg")
        self.assertRegex(sach, r"strings[\s\S]*ffmpeg")

        # Kiểm tra smoke test encoder h264_videotoolbox (4 khung testsrc)
        self.assertRegex(sach, r"-encoders\s*\|\s*grep")
        self.assertRegex(sach, r"testsrc")
        self.assertRegex(sach, r"-frames:v\s+4")
        self.assertIn("h264_videotoolbox", sach)

    def test_notice_co_muc_ffmpeg_lgpl_day_du(self):
        self.assertRegex(self.notice, r"(?im)^#{1,3}\s+.*ffmpeg")
        self.assertRegex(self.notice, r"(?i)LGPL[- ]?2\.1")
        self.assertRegex(self.notice, r"https?://[^\s)]*ffmpeg[^\s)]*")
        self.assertRegex(self.notice, r"\b[0-9a-fA-F]{64}\b")
        self.assertIn("--enable-videotoolbox", self.notice)

        m_ver = re.search(r"FFMPEG_VERSION\s*[:=]\s*[\"']?([0-9]+\.[0-9]+(?:\.[0-9]+)*)[\"']?", self.workflow)
        if m_ver:
            self.assertIn(m_ver.group(1), self.notice)
        m_sha = re.search(r"FFMPEG_SHA256\s*[:=]\s*[\"']?([0-9a-fA-F]{64})[\"']?", self.workflow)
        if m_sha:
            self.assertIn(m_sha.group(1).lower(), self.notice.lower())

    def test_hop_dong_ma_rust_va_webui_ffmpeg(self):
        for bieu_thuc in ("h264_videotoolbox", "-realtime", "-allow_sw", "h264_metadata=aud=insert"):
            self.assertIn(bieu_thuc, self.video_rs, f"src/calls/video.rs thiếu {bieu_thuc}")

        self.assertIn("video_ffmpeg_missing", self.trace_rs, "src/calls/trace.rs thiếu video_ffmpeg_missing")
        self.assertIn("VideoFfmpegMissing", self.service_rs, "src/calls/service.rs thiếu VideoFfmpegMissing")
        self.assertIn("VideoFfmpegMissing", self.udp_rs, "src/calls/udp.rs thiếu VideoFfmpegMissing")
        self.assertIn("video_ffmpeg_missing", self.service_rs, "src/calls/service.rs thiếu video_ffmpeg_missing")
        self.assertIn("video_ffmpeg_missing", self.udp_rs, "src/calls/udp.rs thiếu video_ffmpeg_missing")

        for tep, noi_dung in self.js_files.items():
            self.assertIn("Thiếu ffmpeg — không gửi/nhận được hình", noi_dung, f"{tep} thiếu thông báo thiếu ffmpeg")


if __name__ == "__main__":
    unittest.main()
