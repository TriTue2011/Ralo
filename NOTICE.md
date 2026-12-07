# NOTICE

## Không chính thức
Dự án này **không** liên kết, không được Zalo hay VNG xác nhận. Sử dụng có thể vi phạm điều khoản dịch vụ của Zalo; rủi ro thuộc người dùng.

## Nguồn tham khảo
Phần giao thức và cách tổ chức một số mô-đun được học từ dự án **ctdozlite**
(https://github.com/ctdoteam1110/ctdozlite, commit tham khảo `cde5c7c2e03c07429fe399e4963ca04243ec39e4`),
bản quyền (c) 2026 ctdoteam1110 / thanhdo1110, giấy phép **MIT OR Apache-2.0**.
Mã trong kho này được viết lại độc lập cho dịch vụ chạy nền (không có giao diện đồ họa); tại thời điểm phát hành,
không có tệp nguồn nào trong `src/` được sao chép nguyên văn từ ctdozlite. Nếu về sau một đoạn mã được lấy lại từ ctdozlite,
phải ghi tại đây tên tệp gốc, commit nguồn, sửa đổi, và kèm thông báo bản quyền MIT của tác giả gốc.

Phần giao thức đăng nhập QR Zalo Web (`id.zalo.me`) trong `src/zalo/qr_login/web.rs` được tham khảo từ dự án **zca-js** v2.1.2,
bản quyền (c) 2024 - 2025 RFS-ADRENO, truong9c2208, JustKemForFun, giấy phép **MIT**.
Mã được viết lại độc lập bằng Rust và không sao chép nguyên văn tệp JS vào kho.

Phần giao thức đăng nhập kiểu điện thoại iOS và **Tường nhà (Nhật ký)** trong `src/mobile/` được tham khảo thiết kế giao thức từ dự án **ZolaKit** (ZolaKit-Swift, `hailinhmacduc/zolakit`), bản quyền `Copyright (c) 2026 hailinhmacduc`, giấy phép **MIT**. Mã trong kho này được viết lại độc lập bằng Rust và không sao chép nguyên văn mã nguồn Swift của ZolaKit.

Toàn văn giấy phép MIT của ZolaKit:

```text
MIT License

Copyright (c) 2026 hailinhmacduc

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## FFmpeg (LGPL-2.1, đóng gói trong bản phát hành macOS)
Bản phát hành macOS (`Ralo.app`) đi kèm nhị phân universal (`arm64` + `x86_64`) của **FFmpeg 7.1.1** tại `Ralo.app/Contents/MacOS/ffmpeg`, kèm `ffprobe` (cùng bản dựng, cùng giấy phép) tại `Ralo.app/Contents/MacOS/ffprobe` để đo kích thước/thời lượng video gửi đi.

- **Tên & phiên bản**: `FFmpeg 7.1.1`
- **Giấy phép**: **LGPL-2.1-or-later** (tuyệt đối không bật `--enable-gpl`, `--enable-nonfree`, `--enable-version3`, hay `libx264`).
- **Mã nguồn chính thức**:
  - URL: `https://ffmpeg.org/releases/ffmpeg-7.1.1.tar.xz`
  - SHA-256: `733984395e0dbbe5c046abda2dc49a5544e7e0e1e2366bba849222ae9e3a03b1`
- **Cấu hình dựng** (khớp với `.github/workflows/macos.yml`, dựng out-of-tree bằng `../ffmpeg-7.1.1/configure` cho `arm64` và `x86_64` với `--enable-cross-compile --target-os=darwin`, `MACOSX_DEPLOYMENT_TARGET=12.0`, `-ffile-prefix-map` rồi ghép `lipo`):
  ```text
  --prefix=/
  --disable-everything
  --disable-autodetect
  --disable-shared --enable-static
  --disable-programs --enable-ffmpeg --enable-ffprobe
  --disable-doc --disable-network --disable-debug --enable-stripping
  --enable-pthreads --enable-videotoolbox
  --enable-encoder=h264_videotoolbox --enable-encoder=mjpeg --enable-encoder=pcm_s16le --enable-encoder=aac
  --enable-decoder=h264 --enable-decoder=hevc --enable-decoder=mjpeg --enable-decoder=rawvideo --enable-decoder=pcm_s16le --enable-decoder=pcm_u8 --enable-decoder=pcm_mulaw --enable-decoder=pcm_alaw --enable-decoder=aac --enable-decoder=mp3 --enable-decoder=opus --enable-decoder=vorbis --enable-decoder=flac
  --enable-parser=h264 --enable-parser=hevc --enable-parser=mjpeg --enable-parser=aac --enable-parser=mpegaudio --enable-parser=opus
  --enable-bsf=h264_metadata --enable-bsf=extract_extradata --enable-bsf=dump_extra
  --enable-demuxer=image2pipe --enable-demuxer=mjpeg --enable-demuxer=h264 --enable-demuxer=hevc --enable-demuxer=rawvideo --enable-demuxer=wav --enable-demuxer=aac --enable-demuxer=mp3 --enable-demuxer=ogg --enable-demuxer=flac --enable-demuxer=mov --enable-demuxer=matroska
  --enable-muxer=image2pipe --enable-muxer=mjpeg --enable-muxer=h264 --enable-muxer=rawvideo --enable-muxer=s16le --enable-muxer=adts --enable-muxer=null
  --enable-protocol=pipe --enable-protocol=file
  --enable-indev=lavfi
  --enable-filter=buffer --enable-filter=abuffer --enable-filter=buffersink --enable-filter=abuffersink --enable-filter=format --enable-filter=aformat --enable-filter=null --enable-filter=anull --enable-filter=scale --enable-filter=pad --enable-filter=fps --enable-filter=select --enable-filter=aresample --enable-filter=testsrc --enable-filter=testsrc2
  ```
- **Quyền thay thế của người dùng**: Theo các điều khoản của LGPL-2.1, người dùng có quyền tự do thay thế nhị phân FFmpeg đi kèm bằng bản dựng FFmpeg tương thích của riêng mình bằng cách thay tệp `Ralo.app/Contents/MacOS/ffmpeg` (và ký lại ad-hoc nếu cần trên macOS) hoặc chỉ định đường dẫn qua biến môi trường `FFMPEG_BIN`.

## Không phát tán lại
- Mã JavaScript tải từ máy chủ Zalo và blob WebAssembly của ứng dụng Zalo PC (`libzproto_wasm_bg.*.wasm`) **không** nằm trong kho này
  và không được phép đóng gói lại; giấy phép của ctdozlite chỉ áp dụng cho mã Rust của dự án đó.
- Không chứa dữ liệu, khoá hay phiên đăng nhập của người dùng nào.
