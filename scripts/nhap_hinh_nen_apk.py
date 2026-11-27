#!/usr/bin/env python3
"""Nhập bộ ảnh nền có sẵn của APK Zalo (assets/background/*) vào GÓI ẢNH NGOÀI của một tài khoản để dùng trong hộp «Hình nền» (tab «Từ APK»).

    python3 scripts/nhap_hinh_nen_apk.py <Zalo.apk | Zalo.xapk> <thư mục dữ liệu tài khoản>

Ảnh là tài sản của VNG: chúng KHÔNG nằm trong kho mã và không được đưa vào đó — chỉ chép vào <thư mục tài khoản>/wallpaper-pack/ trên máy của bạn.
Chỉ nhận tệp png/jpg/webp ≤ 1 MB, tên chữ/số/_/- (tên khác bị bỏ qua); không ghi đè thứ ngoài thư mục gói.
"""
import io, os, re, sys, zipfile

OK_NAME = re.compile(r"^[A-Za-z0-9_-]{1,40}\.(png|jpe?g|webp)$")
MAX = 1_048_576


def tim_apk(z):
    """XAPK là zip chứa com.zing.zalo.apk; APK thì dùng thẳng."""
    names = z.namelist()
    if any(n.startswith("assets/") for n in names):
        return z
    for n in names:
        if n.endswith(".apk") and "config." not in n:
            inner = zipfile.ZipFile(io.BytesIO(z.read(n)))
            if any(x.startswith("assets/background/") for x in inner.namelist()):
                return inner
    return None


def main(argv):
    if len(argv) != 3:
        print(__doc__); return 2
    src, dest = argv[1], argv[2]
    if not os.path.isfile(src) or not os.path.isdir(dest):
        print("Tệp APK hoặc thư mục tài khoản không tồn tại."); return 2
    apk = tim_apk(zipfile.ZipFile(src))
    if apk is None:
        print("Không thấy assets/background trong gói này."); return 1
    out = os.path.join(dest, "wallpaper-pack")
    os.makedirs(out, mode=0o700, exist_ok=True)
    n = 0
    for info in apk.infolist():
        if not info.filename.startswith("assets/background/") or info.is_dir():
            continue
        name = os.path.basename(info.filename)
        if not OK_NAME.match(name) or info.file_size > MAX:
            continue
        path = os.path.join(out, name)
        with open(path, "wb") as f:
            f.write(apk.read(info)); os.chmod(path, 0o600)
        n += 1
    print("Đã nhập %d ảnh vào %s" % (n, out)); return 0 if n else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
