#!/usr/bin/env python3
"""Xuất hình nền từ Telegram gateway (GET /api/backgrounds) về thư mục Zalo wallpaper-tele/.

Quy định:
- Chỉ dùng thư viện chuẩn Python 3.
- KHÔNG nhận khoá truy cập qua tham số dòng lệnh; chỉ nhận đường dẫn tới tệp chứa khoá.
- Bỏ qua loại màu / chuyển màu (Zalo đã có tab riêng). Chỉ tải loại ảnh / mẫu (wallpaper / pattern).
- Tên tệp an toàn: tg_<id>.<đuôi> (chữ số, gạch dưới, gạch ngang; tối đa 40 ký tự).
- Ghi index.json chứa danh sách hình nền (id, name/slug, kind, file).
- Có trần số ảnh (200), dung lượng mỗi ảnh (5 MB) và thời gian chờ (timeout).
- Chạy lại không tải lại ảnh đã có hợp lệ trên đĩa.

Cách dùng:
    python3 tools/xuat_hinh_nen_tele.py <địa_chỉ_gateway> <tệp_khoá_truy_cập> [--dest <thư_mục_đích>]
Ví dụ:
    python3 tools/xuat_hinh_nen_tele.py http://127.0.0.1:8090 /path/to/tele_token.txt --dest data/wallpaper-tele/
"""

import argparse
import json
import os
import re
import sys
import unicodedata
import urllib.error
import urllib.parse
import urllib.request

MAX_IMAGES = 200
MAX_IMAGE_BYTES = 5 * 1024 * 1024  # 5 MB
DEFAULT_TIMEOUT = 20  # giây
DEFAULT_DEST = "data/wallpaper-tele"

# Tên tệp an toàn khớp với kiểm tra pack_name_ok ở server
SAFE_STEM_RE = re.compile(r"^[A-Za-z0-9_-]{1,40}$")
SAFE_FILE_RE = re.compile(r"^[A-Za-z0-9_-]{1,40}\.(png|jpe?g|webp)$")


def slugify(text: str) -> str:
    """Tạo slug ASCII đơn giản từ chuỗi Unicode tiếng Việt/Anh."""
    if not text:
        return ""
    # Chuyển ký tự đ/Đ
    text = text.replace("đ", "d").replace("Đ", "d")
    s = unicodedata.normalize("NFKD", text).encode("ascii", "ignore").decode("ascii")
    s = re.sub(r"[^a-zA-Z0-9]+", "-", s).strip("-").lower()
    return s[:40]


def safe_id_string(raw_id: str) -> str:
    """Chuyển ID bất kỳ thành chuỗi an toàn chỉ gồm chữ, số, _, -."""
    s = re.sub(r"[^A-Za-z0-9_-]", "_", str(raw_id).strip())
    # Cắt ngắn nếu quá dài để tg_<safe_id> không quá 40 ký tự (tg_ chiếm 3 ký tự)
    return s[:36] or "unknown"


def detect_extension(data: bytes, content_type: str = "") -> str:
    """Xác định đuôi tệp từ magic bytes hoặc Content-Type."""
    if data.startswith(b"\xff\xd8\xff"):
        return "jpg"
    if data.startswith(b"\x89PNG\r\n\x1a\n"):
        return "png"
    if len(data) >= 12 and data[:4] == b"RIFF" and data[8:12] == b"WEBP":
        return "webp"
    ct = (content_type or "").lower()
    if "image/png" in ct:
        return "png"
    if "image/webp" in ct:
        return "webp"
    if "image/jpeg" in ct:
        return "jpg"
    return "jpg"


def read_token_from_file(token_file_path: str) -> str:
    """Đọc khoá truy cập từ tệp, đảm bảo không rỗng."""
    if not os.path.isfile(token_file_path):
        raise FileNotFoundError(f"Tệp khoá truy cập không tồn tại: {token_file_path}")
    with open(token_file_path, "r", encoding="utf-8") as f:
        token = f.read().strip()
    if not token:
        raise ValueError(f"Tệp khoá truy cập rỗng: {token_file_path}")
    return token


def build_request(url: str, token: str, timeout: int = DEFAULT_TIMEOUT) -> urllib.request.Request:
    """Tạo HTTP Request có xác thực token qua Header."""
    auth_header = token if token.startswith("Bearer ") else f"Bearer {token}"
    headers = {
        "Authorization": auth_header,
        "X-Access-Token": token,
        "User-Agent": "ZaloTeleWallpaperSync/1.0",
        "Accept": "application/json, image/*, */*",
    }
    return urllib.request.Request(url, headers=headers)


def fetch_backgrounds(gateway_url: str, token: str, timeout: int = DEFAULT_TIMEOUT) -> list:
    """Gọi Tele gateway GET /api/backgrounds và trả về danh sách backgrounds."""
    endpoint = f"{gateway_url.rstrip('/')}/api/backgrounds"
    req = build_request(endpoint, token, timeout=timeout)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            status = resp.status if hasattr(resp, "status") else resp.getcode()
            if status != 200:
                raise RuntimeError(f"Tele gateway trả về mã {status} cho {endpoint}")
            payload = resp.read()
            data = json.loads(payload.decode("utf-8"))
            if isinstance(data, dict):
                return data.get("backgrounds", [])
            elif isinstance(data, list):
                return data
            return []
    except urllib.error.HTTPError as e:
        raise RuntimeError(f"HTTP Error {e.code} khi gọi {endpoint}: {e.reason}")
    except urllib.error.URLError as e:
        raise RuntimeError(f"Lỗi kết nối tới {endpoint}: {e.reason}")


def is_eligible_background(bg: dict) -> bool:
    """Kiểm tra hình nền có phải loại ảnh/mẫu (wallpaper / pattern) không.

    Bỏ qua màu (fill / solid / gradient / freeform) vì Zalo đã có tab riêng.
    """
    if not isinstance(bg, dict):
        return False
    kind = str(bg.get("kind", "")).lower()
    raw_type = bg.get("type", {})
    type_str = raw_type.get("@type", "") if isinstance(raw_type, dict) else ""

    # Bỏ loại màu / chuyển màu
    if kind in ("fill", "color", "gradient", "freeform") or type_str == "backgroundTypeFill":
        return False
    # Theme không có tài liệu/file ảnh cũng bỏ qua
    if kind == "theme" or type_str == "backgroundTypeChatTheme":
        return False

    # Chấp nhận kind wallpaper hoặc pattern
    if kind in ("wallpaper", "pattern") or type_str in ("backgroundTypeWallpaper", "backgroundTypePattern"):
        return True

    # Nếu không ghi rõ kind nhưng có tệp ảnh và không có trường fill
    if "fill" not in bg and (bg.get("file") or bg.get("thumb_file")):
        return True

    return False


def get_file_download_url(gateway_url: str, bg: dict) -> tuple:
    """Xác định ID tệp và URL tải ảnh từ đối tượng background."""
    file_id = bg.get("file") or bg.get("thumb_file")
    if not file_id and isinstance(bg.get("document"), dict):
        doc = bg["document"]
        if isinstance(doc.get("document"), dict) and doc["document"].get("id"):
            file_id = doc["document"]["id"]
        elif isinstance(doc.get("thumbnail"), dict) and isinstance(doc["thumbnail"].get("file"), dict):
            file_id = doc["thumbnail"]["file"].get("id")

    if not file_id:
        return None, None

    file_str = str(file_id)
    if file_str.startswith("http://") or file_str.startswith("https://"):
        return file_id, file_str
    if file_str.startswith("/"):
        return file_id, urllib.parse.urljoin(gateway_url, file_str)
    return file_id, f"{gateway_url.rstrip('/')}/api/file/{file_str}"


def download_image(url: str, token: str, timeout: int = DEFAULT_TIMEOUT, max_bytes: int = MAX_IMAGE_BYTES) -> tuple:
    """Tải tệp ảnh theo stream, kiểm soát dung lượng không vượt max_bytes."""
    req = build_request(url, token, timeout=timeout)
    chunks = []
    total = 0
    content_type = ""

    with urllib.request.urlopen(req, timeout=timeout) as resp:
        content_type = resp.headers.get("Content-Type", "")
        cl_str = resp.headers.get("Content-Length")
        if cl_str:
            try:
                if int(cl_str) > max_bytes:
                    return None, f"Dung lượng báo trước {cl_str} bytes vượt trần {max_bytes} bytes"
            except ValueError:
                pass

        while True:
            chunk = resp.read(65536)
            if not chunk:
                break
            chunks.append(chunk)
            total += len(chunk)
            if total > max_bytes:
                return None, f"Dung lượng thực tế đã vượt trần {max_bytes} bytes"

    data = b"".join(chunks)
    if not data:
        return None, "Dữ liệu ảnh rỗng"
    ext = detect_extension(data, content_type)
    return (data, ext), None


def export_tele_wallpapers(gateway_url: str, token_file: str, dest_dir: str = DEFAULT_DEST,
                           timeout: int = DEFAULT_TIMEOUT, max_images: int = MAX_IMAGES,
                           max_bytes: int = MAX_IMAGE_BYTES) -> dict:
    """Hàm chính thực hiện xuất hình nền Telegram."""
    token = read_token_from_file(token_file)
    os.makedirs(dest_dir, mode=0o700, exist_ok=True)

    print(f"[*] Đang lấy danh sách hình nền từ {gateway_url}...")
    backgrounds = fetch_backgrounds(gateway_url, token, timeout=timeout)
    print(f"[*] Đã nhận {len(backgrounds)} mục từ Telegram gateway.")

    index_entries = []
    downloaded_count = 0
    reused_count = 0
    skipped_count = 0

    for bg in backgrounds:
        if len(index_entries) >= max_images:
            print(f"[*] Đã đạt giới hạn trần {max_images} ảnh.")
            break

        if not is_eligible_background(bg):
            skipped_count += 1
            continue

        raw_id = str(bg.get("id", "") or "")
        file_id, download_url = get_file_download_url(gateway_url, bg)
        if not download_url:
            skipped_count += 1
            continue

        safe_id = safe_id_string(raw_id or file_id)
        stem = f"tg_{safe_id}"[:40]

        # Kiểm tra xem ảnh đã tồn tại trên đĩa chưa (chạy lại không tải lại)
        existing_file = None
        for cand_ext in ("jpg", "png", "webp", "jpeg"):
            cand_name = f"{stem}.{cand_ext}"
            cand_path = os.path.join(dest_dir, cand_name)
            if os.path.isfile(cand_path):
                sz = os.path.getsize(cand_path)
                if 0 < sz <= max_bytes:
                    existing_file = cand_name
                    break

        bg_name = str(bg.get("name") or "").strip()
        display_name = bg_name or safe_id
        slug = slugify(bg_name) if bg_name else safe_id
        kind = str(bg.get("kind") or "wallpaper")

        if existing_file:
            reused_count += 1
            index_entries.append({
                "id": raw_id or safe_id,
                "name": display_name,
                "slug": slug,
                "kind": kind,
                "file": existing_file,
            })
            continue

        # Tải ảnh mới
        try:
            res, err = download_image(download_url, token, timeout=timeout, max_bytes=max_bytes)
            if err:
                print(f"[-] Bỏ qua ảnh {stem} ({download_url}): {err}")
                skipped_count += 1
                continue
            data, ext = res
            target_name = f"{stem}.{ext}"
            target_path = os.path.join(dest_dir, target_name)
            temp_path = os.path.join(dest_dir, f".tmp_{target_name}")

            with open(temp_path, "wb") as f:
                f.write(data)
                f.flush()
                os.fsync(f.fileno())
            os.chmod(temp_path, 0o600)
            os.replace(temp_path, target_path)

            downloaded_count += 1
            index_entries.append({
                "id": raw_id or safe_id,
                "name": display_name,
                "slug": slug,
                "kind": kind,
                "file": target_name,
            })
        except Exception as e:
            print(f"[-] Lỗi tải {download_url}: {e}")
            skipped_count += 1

    # Ghi index.json nguyên tử
    index_path = os.path.join(dest_dir, "index.json")
    temp_index = os.path.join(dest_dir, ".tmp_index.json")
    with open(temp_index, "w", encoding="utf-8") as f:
        json.dump(index_entries, f, ensure_ascii=False, indent=2, sort_keys=True)
        f.flush()
        os.fsync(f.fileno())
    os.chmod(temp_index, 0o600)
    os.replace(temp_index, index_path)

    report = {
        "total_in_index": len(index_entries),
        "downloaded": downloaded_count,
        "reused": reused_count,
        "skipped": skipped_count,
        "dest": os.path.abspath(dest_dir),
    }
    print(f"[+] Hoàn tất! Tải mới: {downloaded_count}, Dùng lại: {reused_count}, Bỏ qua: {skipped_count}, Tổng index: {len(index_entries)}")
    print(f"[+] Đã ghi index vào {index_path}")
    return report


def main(argv=None) -> int:
    if argv is None:
        argv = sys.argv[1:]

    # Cảnh báo nghiêm cấm nhận khoá trực tiếp qua dòng lệnh
    for arg in argv:
        if arg.startswith("--token") or arg.startswith("--key") or arg == "-k":
            sys.stderr.write("Lỗi bảo mật: KHÔNG nhận khoá truy cập trực tiếp qua dòng lệnh. Hãy lưu khoá vào tệp và truyền đường dẫn tệp.\n")
            return 2

    parser = argparse.ArgumentParser(
        description="Xuất hình nền từ Telegram gateway (GET /api/backgrounds) về Zalo data/wallpaper-tele/",
        epilog="Khoá truy cập bắt buộc phải nằm trong tệp riêng (không nhận trực tiếp qua dòng lệnh)."
    )
    parser.add_argument("gateway_pos", nargs="?", default=None, help="Địa chỉ Telegram gateway (ví dụ http://127.0.0.1:8090)")
    parser.add_argument("token_file_pos", nargs="?", default=None, help="Đường dẫn tới tệp chứa khoá truy cập")
    parser.add_argument("--gateway", dest="gateway_opt", default=None, help="Địa chỉ Telegram gateway")
    parser.add_argument("--token-file", dest="token_file_opt", default=None, help="Đường dẫn tệp chứa khoá truy cập")
    parser.add_argument("--dest", default=DEFAULT_DEST, help=f"Thư mục lưu ảnh và index.json (mặc định: {DEFAULT_DEST})")
    parser.add_argument("--timeout", type=int, default=DEFAULT_TIMEOUT, help=f"Thời gian chờ kết nối (mặc định: {DEFAULT_TIMEOUT}s)")
    parser.add_argument("--max-images", type=int, default=MAX_IMAGES, help=f"Trần số ảnh tối đa (mặc định: {MAX_IMAGES})")
    parser.add_argument("--max-bytes", type=int, default=MAX_IMAGE_BYTES, help=f"Trần dung lượng mỗi ảnh (mặc định: 5MB)")

    args = parser.parse_args(argv)

    gateway = args.gateway_pos or args.gateway_opt
    token_file = args.token_file_pos or args.token_file_opt

    if not gateway or not token_file:
        parser.print_help(sys.stderr)
        sys.stderr.write("\nLỗi: Thiếu địa chỉ gateway hoặc đường dẫn tệp chứa khoá truy cập.\n")
        return 2

    try:
        export_tele_wallpapers(
            gateway_url=gateway,
            token_file=token_file,
            dest_dir=args.dest,
            timeout=args.timeout,
            max_images=args.max_images,
            max_bytes=args.max_bytes,
        )
        return 0
    except Exception as e:
        sys.stderr.write(f"Lỗi: {e}\n")
        return 1


if __name__ == "__main__":
    sys.exit(main())
