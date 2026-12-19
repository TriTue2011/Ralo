# Tường nhà — kiểm kê nguồn tĩnh và hợp đồng đăng bài

Ngày 12/12/2026. Phạm vi: nguồn iOS ZolaKit và phần feed Android được cung cấp; không quan sát mạng, không giải mã TLS, không gửi bài thật. Đây **chưa phải mức ngang đầy đủ app Zalo**. “Có model đọc” không đồng nghĩa “biết gói ghi”. Không khẳng định app không có một tính năng chỉ vì chưa thấy trong nguồn trích xuất.

## Căn cứ nguồn

Các đường dẫn dưới đây tương đối từ gốc kho, chỉ để tra cứu, không sửa/đưa `tham-khao/` vào thay đổi.

- `tham-khao/zolakit/Sources/ZolaKit/ZolaFeedComposer.swift:4`: lệnh chữ 1233/4; :7–12: text UTF-8, tagCount UInt8/uid Int32, tọa độ Double, tên địa điểm Int16/UTF-8, privacy Int16, danh sách Int16/Int32, mutual byte, sáu trường typo, checkin byte.
- Cùng tệp :15–24: ảnh đơn 1796/1; tagCount/tên địa điểm/privacy/list dùng Int32; upload 166/3, uploadFeature=1, destId/destType=0, đọc sFileId/photo_id. Chỉ có mẫu ảnh đơn.
- `tham-khao/zolakit/Tests/ZolaKitTests/ZolaFeedComposerTests.swift:6`: hex chữ 108 byte; :62: hex ảnh 142 byte. Các vector Rust hiện có giữ nguyên.
- `tham-khao/apk-26-10-02/feed/models/dp.java:36`: ratio, text_color, bg_color, align, type_bg_render, typo_type (mặc định 12); :63: điều kiện isValid. Không có trường font/cỡ chữ trong model này.
- `tham-khao/apk-26-10-02/feed/models/bh.java:195`: typofeed/typofeed_info; :290: stickerId; :391: music; :401: video; đây là nội dung feed, chưa phải serializer gói đăng.
- `tham-khao/apk-26-10-02/feed/g/cb.java:246`: album_info/album_items; :514: ftype; :520: iscmtable; :535: tags; :543: privacy/privacy_share_list; :779: voice; :802: stickerId; :935: music. Đây là parser đọc.
- `tham-khao/apk-26-10-02/feed/models/PrivacyInfo.java:415`: type=2 danh sách; :440, :518: type=3/danh sách khác. Chưa đủ chứng minh ý nghĩa include/exclude và tương thích byte với iOS.
- `tham-khao/apk-26-10-02/feed/models/cg.java:15`: icon/bg/gradient, :49: start_color/end_color; `models/cm.java:18`: effect_id/background_color/background_url/overlay_color/decor_frame. Không có căn cứ gắn những model này trực tiếp vào gói typo iOS.
- `tham-khao/apk-26-10-02/feed/components/FeedBackgroundView.java:270`: setTextSize từ control.qe; :345: danh sách lớp nền; :359: typo id. Định nghĩa `control/qe.java` không có trong nguồn feed được cung cấp. Không tìm được endpoint/lệnh tải catalog; không có danh sách nền/phông hoàn chỉnh để chép hằng.
- `tham-khao/apk-26-11-02-chuoi-feed.txt:31`: mFontFace; :37: setTypoId; :190: chat_share_feed@entry_expire_time; :303: nút sticker; :352, :387: preview custom typo. Chuỗi dex chỉ xác nhận tên tồn tại; không đủ suy ra schema, catalog, lệnh hay rằng thời hạn này áp dụng cho bài Tường nhà.

## Kiểm kê loại bài và tùy chọn

| Loại / tùy chọn | Trước thay đổi | Khả năng từ nguồn / sau thay đổi | Thiếu gì / lỗi khi yêu cầu |
|---|---|---|---|
| Chữ thường | Có builder + REST | Giữ 1233/4 | Không |
| Chữ nền/typo | Có sáu trường | JSON `typofeed`, giữ thứ tự byte iOS | Chưa có catalog hợp lệ theo phiên bản |
| Màu chữ/nền | Có i32 | Nhận signed i32; không bịa palette | Catalog `colors.values=[]` nghĩa chưa biết |
| Tỉ lệ/căn lề/kiểu render | Có ratio/align/type_bg_render | ratio hữu hạn >0; align/render giữ raw i32 theo caller | Chưa biết enum/nhãn đầy đủ, không tự gán trái/giữa/phải |
| ID nền / template | Builder cũ dùng typo_type cho slot Int32 typofeed | Giữ cách ghi cũ, chưa xác nhận cách chọn preset | Feed đọc có content.typofeed riêng typofeed_info.typo_type (src/mobile/timeline.rs:1523); thiếu ánh xạ ID/asset/CDN/config, không bảo đảm typo_type là ID template |
| Gradient/ảnh nền/lớp phủ/khung/effect | Có model Android | Chưa đủ gói đăng iOS | `chua_ho_tro:gradient`, `:background_url`, `:effect_id`, `:overlay_color`, `:decor_frame` |
| PHÔNG/cỡ chữ/đậm/nghiêng | Chuỗi/render cục bộ, không có trong dp | Chưa đủ bằng chứng trường gói ghi | `chua_ho_tro:font`, `:font_size`, `:bold`, `:italic`; không nhầm ratio với cỡ chữ |
| Ảnh đơn + caption + kích thước | Có multipart/upload | Thêm JSON photo_id hoặc base64, tái dùng upload | Không tải URL tùy ý; ảnh nhỏ chịu trần JSON |
| Ảnh 1..N / album / caption mỗi ảnh / sắp xếp | Chỉ ảnh đơn | N>1/album chưa đủ serializer/lệnh/finalize upload | `chua_ho_tro:photos`, `:album` |
| Video / thumbnail / thời lượng / blending | Model đọc | Chưa biết upload video feed và gói đăng/finalize | `chua_ho_tro:video`; không tái dùng upload ảnh cho video |
| Liên kết có preview/title/description/image | Model nội dung đọc | URL trong chữ vẫn là chữ, không hứa sinh preview | `chua_ho_tro:link`; thiếu request lấy preview và serializer |
| Nhạc / lời / voice | Model đọc | Chưa có composer ghi và media identity | `chua_ho_tro:music`, `:voice` |
| Vị trí (lon/lat/name) | Builder ghi giá trị rỗng | Thêm cho chữ và ảnh theo layout iOS | Chưa có API tìm địa điểm; caller cung cấp tọa độ/tên |
| Check-in | Byte chữ =0 | Thêm `checkin` bool cho chữ; yêu cầu location | Ảnh `chua_ho_tro:photo.checkin` vì chưa xác định byte |
| Gắn thẻ bạn bè | Count=0 | Thêm `tags` uid i32 dương, tối đa 255 | Không phải mention có offset; chưa có tag vị trí trên ảnh |
| Chỉ mình tôi / bạn bè | Có (1/0) | Giữ mặc định only_me, nhận friends/0 | Không |
| Công khai | `public` từng bị alias thành friends | REST từ chối để không báo sai quyền | `chua_ho_tro:privacy` |
| Danh sách tùy chọn / trừ / nhóm bạn | Có slot list nhưng luôn 0 | Chưa đủ semantics type 2/3 trên iOS | `chua_ho_tro:privacy` hoặc `:privacy_ids` |
| addMutualTimeline | Byte cố định 0 | Chưa biết side effect/điều kiện | `chua_ho_tro:add_mutual_timeline` |
| Hẹn giờ / thời hạn | Không có | Chưa xác nhận app có cho Tường nhà, thiếu lệnh/trường/đơn vị | `chua_ho_tro:schedule_at`, `:expires_in` |
| Sticker / khoảnh khắc (story) | Model/chuỗi | Chưa có composer, upload, audience/TTL | `chua_ho_tro:sticker`, `:story` |
| Bật/tắt bình luận / reaction | Đọc iscmtable | Chưa có trường ghi / lệnh thay đổi | `chua_ho_tro:comments_enabled`, `:reactions_enabled` |
| Hashtag / chia sẻ bài / OA / quảng cáo / poll | Model feed không chứng minh composer cá nhân | Hashtag gõ trong text được giữ nguyên; các cấu trúc riêng chưa hỗ trợ | `chua_ho_tro:hashtag`, `:share`, `:poll`; không đưa loại đọc vào composer |

Lưu ý: `content.typofeed` và `typofeed_info.typo_type` trong feed không được tự coi là cùng một danh sách ID. Builder hiện giữ cách ghi cũ; chưa chứng minh chọn được template cụ thể.

Chỉ chữ/ảnh đơn có vector đối chiếu nguồn độc lập. Tag/location/checkin/typo có test layout tổng hợp theo tài liệu nguồn, **chưa có capture độc lập cho giá trị khác mặc định**. Không tuyên bố các trường mới đã chạy thật.

## REST cho UI và Home Assistant

Mọi route dùng xác thực app hiện có. `POST` còn cần phiên mobile; lỗi trước upload/socket. Chọn tài khoản qua `?account=<uid>` hoặc JSON `account` theo middleware hiện có; GET catalog không yêu cầu đăng nhập mobile. Chưa triển khai service HA (việc sau trong zalo_call).

### POST /api/timeline/post

Content-Type application/json; toàn bộ body tối đa 65536 byte (middleware), vượt trả 413. Giữ payload cũ `{text,privacy,typofeed}`. `type` mặc định `text`, hỗ trợ `text`/`photo`. Không bỏ qua khóa lạ, kể cả null/false: HTTP 400 `{"error":"chua_ho_tro:<khóa>"}`. Kiểu bài chưa hỗ trợ: `chua_ho_tro:<type>`. Khóa lạ trong typofeed/location có đường dẫn tương ứng. Sai kiểu dữ liệu đã hỗ trợ trả 400 mã `*_khong_hop_le`.

| Trường | Hợp đồng |
|---|---|
| account | Chuỗi UID lựa chọn tài khoản, tùy chọn |
| type | `text` (mặc định) hoặc `photo` |
| text / caption | Chuỗi UTF-8, tối đa 10000 byte, chỉ truyền một trong hai; text cần khác trắng, ảnh cho phép rỗng |
| privacy | Bỏ/null: `only_me`; nhận `only_me`/`1`/1 và `friends`/`0`/0; chuỗi quyền được trim/không phân biệt hoa thường, chuỗi rỗng vẫn only_me để tương thích. Giá trị khác trả `chua_ho_tro:privacy`; `public` không đồng nghĩa friends |
| typofeed | Chỉ chữ; null/bỏ = thường. Object phải đủ sáu trường: typo_type, text_color, bg_color, align, type_bg_render i32 và ratio f64 hữu hạn >0. Không có trường phông/cỡ chữ. Ảnh trả `chua_ho_tro:photo.typofeed` |
| tags | Array UID i32 dương, tối đa 255; mặc định [] |
| location | Bỏ/null hoặc object đủ longitude f64 [-180,180], latitude f64 [-90,90], name UTF-8 tối đa 32767 byte; không nhận trường thêm |
| checkin | Bool mặc định false; true cần location, chỉ chữ |
| photo_id | Ảnh đã upload feed: số i64 dương hoặc chuỗi thập phân (nên dùng chuỗi để tránh JS mất chính xác) |
| width / height | Cùng photo_id: số nguyên i32 dương, bắt buộc |
| data_base64 | Ảnh đơn, base64 chuẩn không prefix data URI; đo kích thước từ nội dung, dùng upload_timeline_photo. Không truyền đồng thời photo_id/width/height. Trần body 64 KiB bao gồm base64 nên chỉ dành ảnh nhỏ; dùng multipart cho ảnh lớn |

Ví dụ chữ có vị trí:

```json
{"text":"Xin chào","tags":[123456],"location":{"longitude":106.7,"latitude":10.8,"name":"TP.HCM"},"checkin":true}
```

Ví dụ typo (giá trị raw minh họa từ model, không phải preset được bảo đảm):

```json
{"text":"Chào ngày mới","privacy":"only_me","typofeed":{"typo_type":12,"text_color":-12241621,"bg_color":-132877,"ratio":0.85,"align":1,"type_bg_render":0}}
```

Ví dụ ảnh đã upload:

```json
{"type":"photo","photo_id":"50000000001","width":1080,"height":1080,"caption":"Ảnh của tôi"}
```

Thành công giữ `{ok:true,feed_id,privacy,data}`; privacy là tên snake_case. feed_id theo parser hiện có, có thể null khi upstream không trả ID; `data` giữ phản hồi upstream. Không tự retry POST khi timeout vì có thể tạo bài trùng. Lỗi phiên/upload/socket dùng mã hiện có, không cam kết rollback ảnh đã upload nếu đăng thất bại.

### POST /api/timeline/post_photo (tương thích)

Giữ multipart `file`, `caption`, `privacy`, lựa chọn account qua query. Dùng upload hiện có cho ảnh lớn. Từ chối trường thêm hoặc nhiều phần file nhận được; chưa nhận tag/location/typo ở route này — dùng JSON với photo_id/base64. Giữ response cũ có photo_id/width/height. `public` cũng bị từ chối, mặc định only_me. Caption quá dài được chặn trước upload.

### GET /api/timeline/post_options

Trả object version=1, default_privacy, types, privacy, limits, supported_settings, unsupported, photo_input và typofeed. `typofeed` có fields/colors/backgrounds/fonts/font_sizes/alignments/render_types; mọi danh sách chưa biết để [] với catalog_status=unknown, catalog_endpoint=null và reason. Đây là **catalog khả năng**, không phải catalog đầy đủ preset Zalo. `unsupported` là gợi ý tính năng chính; mọi khóa khác cũng bị từ chối. Client không được hiểu [] là app không có phông/nền.

Đề xuất UI/HA: lấy catalog để ẩn/giải thích lựa chọn chưa có; mặc định chỉ mình tôi; không tự đổi quyền; không render enum căn lề/phông đoán. Cần bổ sung nguồn `control.qe` và call site nạp cấu hình/composer trước khi hỗ trợ toàn bộ nền/phông và media khác.

## Kiểm chứng

Giữ `privacy_default_is_only_me`, hai vector hex ZolaKit; thêm test layout tag/location/checkin/typo, overflow số lượng UID, tọa độ, ratio NaN, lỗi option và catalog. Chưa chạy cargo/build/test Rust theo yêu cầu người giao việc; chi tiết kiểm tra thực tế xem KET-QUA.md. Không đổi timeline.js.


## Bổ sung ralo-dang-bai-ha (ưu tiên các mục cũ tương ứng)

- `POST /api/timeline/post` nhận cả JSON cũ và multipart/form-data: đúng một `file`, trường chuỗi `text` hoặc `caption`, `privacy`, `type` (mặc định photo), `typo_preset`; `tags`, `location`, `checkin`, `typofeed` dùng chuỗi JSON. Ảnh đo bằng chữ ký nội dung và kích thước, không tin filename/MIME. Giữ trần upload hiện có **15 MiB**; thân multipart tối đa 15 MiB + 64 KiB trường + 8 KiB overhead, thời gian đọc tối đa 60 giây. JSON/base64 vẫn chịu 64 KiB. Chọn tài khoản multipart bằng query `?account=UID`; nếu truyền trường account thì phải khớp phiên đã chọn.
- Không trộn `file` với photo_id/width/height/data_base64. Nhiều ảnh/album/video vẫn chưa hỗ trợ. Video đi kèm ảnh trả HTTP 400 `khong_ho_tro:video_va_anh_cung_bai`.
- Mỗi lần đọc feed hoặc chi tiết bài, bộ sáu trường typofeed_info đầy đủ, ratio hữu hạn dương được ghi vào `timeline-presets.json` trong thư mục runtime tài khoản. Không tự điền trường thiếu. ID SHA-256 của mảng sáu giá trị theo thứ tự cố định: typo_type, text_color, bg_color, align, ratio, type_bg_render. Khử trùng theo ID, cộng seen theo mỗi lần gặp (đọc lại vẫn cộng); tối đa 4096 bộ mỗi tài khoản. Ghi atomic/private, khóa read-modify-write tránh mất cập nhật đồng thời. Không lưu caption/tên/UID từ feed; `sample` dùng chữ trung tính “Chữ mẫu” (7 ký tự).
- `GET /api/timeline/post_options` thêm `typo_presets: [{id, typo_type, text_color, bg_color, align, ratio, type_bg_render, seen, sample}]`, rỗng trước khi thấy mẫu thật. Các danh sách font/kiểu chưa biết vẫn rỗng; không cam kết preset là asset/background ID chính thức của Zalo. Chưa đối chiếu bài gửi thật có chọn đúng mẫu trên app hay không.
- POST chữ nhận `typo_preset` tra trong catalog của chính tài khoản; ID không có trả 400, không nhận cùng typofeed raw. Typofeed raw vẫn tương thích. Ảnh vẫn từ chối kiểu nền/check-in theo giới hạn gói hiện có.
- UI tải catalog sau feed, ẩn ô chọn nếu rỗng, xem trước màu chữ/nền và gửi ID. Chọn ảnh sẽ xóa preset đang chọn. Bản vá HA và ví dụ nằm trong `ha-patch/README.md`.
- Fixture Rust bổ sung multipart >64 KiB, preset ổn định, khử trùng, riêng tư/cách ly tài khoản và lỗi video+ảnh. **Chưa biên dịch/chạy fixture Rust vì yêu cầu không cargo**. Node/pytest/py_compile xem kết quả thực trong KET-QUA.md.

## Bổ sung APK 26.11.02 — Quyền xem, địa điểm gần đây và đính kèm nhạc (ưu tiên các mục cũ tương ứng)

Phạm vi: đối chiếu tĩnh thêm nguồn APK 26.11.02 (`tham-khao/apk-26-11-02/...`, chỉ tra cứu, không sửa) và cập nhật hợp đồng Ralo tương ứng. Không quan sát mạng, không gửi bài thật.

### 1. Quyền xem (`privacy` / `privacy_ids`)

Căn cứ `tham-khao/apk-26-11-02/java-dex4/sources/com/zing/zalo/social/data/common/base/PrivacyInfo.java:4-12, 33, 90-108, 145-160, 369-375, 404-406, 464-469, 524-530`:

| Mã | Tên Ralo | Ý nghĩa | Danh sách `privacy_ids` |
|---|---|---|---|
| `0` | `friends` | Tất cả bạn bè | Rỗng |
| `1` | `only_me` | Chỉ mình tôi | Rỗng |
| `2` | `some` | Một số bạn bè (include list) | `1..=100` UID bạn bè dương `i32 LE` |
| `3` | `except` | Bạn bè ngoại trừ (exclude list) | `1..=100` UID bạn bè dương `i32 LE` |

- Không có loại `4`, `5`, `6`. `public` và `custom` vẫn bị từ chối.
- **«Bạn bè từ danh bạ»** (menu ID `70`; `MenuListPopupView.java:53,230`, `gi1.java:234-247`, `UpdateStatusView.java:983-992, 1376-1391`): chỉ là UI chọn người từ danh bạ → gửi `privacy = 2` + `privacy_ids`.
- **«Bạn bè trong nhóm»** (menu ID `80`; `MenuListPopupView.java:55,233`, `gi1.java:256-272`, `qxi.java:196-226`, `PrivacyShareListView.java:83-91`, `PrivacyPickGroupView.java:162-173`, `UpdateStatusView.java:5673-5679`): chọn nhóm → lọc thành viên là bạn bè khác bản thân (tối đa `100`) → gửi `privacy = 2` + UID thành viên (**không** gửi group id).
- **Giới hạn 100 UID**: `UpdateStatusView.java:961,986`, `qxi.java:215-218`, `ke0.java:144-164`, `g1v.java:3338`.
- **Layout byte** (`j620.java:195-255`, `ggj.java:7-216`, `p620.java:318-328`):
  - `1233/4` (chữ/typo/sticker/link, `j620.r`): `type: i16 LE`, `count: i16 LE`, `uids: [i32 LE; count]`.
  - `1796/1` (ảnh đơn), `1245/11` (nhiều ảnh/album), `1606/3` (video) (`j620.q`): `type: i32 LE`, `count: i32 LE`, `uids: [i32 LE; count]`.
- **Kiểm tra ở Ralo**: đổi UID PC→mobile qua `id_map`; chặn tự chọn bản thân, danh sách rỗng hoặc vượt quá `100` UID.

### 2. Vị trí / Địa điểm gần đây (`GET /api/timeline/places`)

- **Lệnh socket**: `cmd = 813, subCmd = 0` (`kmb.java:53-91`, `LocationPickerView.java:368-406`, `p620.java:10-13,318-320`), payload 25 byte LE `[lon: f64, lat: f64, page: i32, limit: i32, srcType: u8]` (kinh độ trước, vĩ độ sau).
- **Response** (`k8b.java:668-715`, `rse.java:5-38`, `wpy.java:258-288`, `jte.java:5-22`): `data.srcType`, `data.current_location`, `data.entries[]` (`title`, `address` đã bỏ ký tự PUA `[\uE000-\uF8FF]`, `location.lat`/`lon`, `placeId`, `srcId`, `distance`).
- **Không có tìm kiếm địa điểm theo từ khoá không kèm toạ độ** trong APK 26.11.02 (không có thanh tìm kiếm ở `PickLocationBottomSheet`/`LocationPickerView`, không gọi Google/Goong/Foursquare/Nominatim). Ralo chỉ lấy toạ độ từ thiết bị (`navigator.geolocation`), **không** dùng vị trí máy chủ; nếu từ chối quyền vị trí ⇒ báo `"Cho phép truy cập vị trí để hiện địa điểm gần đây"`.
- **Khi đăng bài** (`j620.k:140-158`, `j620.j:120-138`): chỉ gửi `(lon, lat, name)` — **không** gửi `placeId`/`srcId`.
- **Android APK**: bổ sung quyền `ACCESS_FINE_LOCATION`/`ACCESS_COARSE_LOCATION`, bật `setGeolocationEnabled(true)` và xử lý `onGeolocationPermissionsShowPrompt` (chỉ cấp cho cùng origin máy chủ).

### 3. Đính kèm nhạc (`song`)

- **Kết luận**: **ĐÚNG** là nhạc chỉ đính kèm được với **Ảnh đơn** (`ftype=2`, cmd `1796/1` hoặc `1246`) và **Nhiều ảnh / Album bài đăng** (`ftype=3`, cmd `1245/11`). Căn cứ: `UpdateStatusView.java:995-1005, 1341-1345, 1872-1877, 4888-4889, 5042-5054, 7102-7108`, `ggj.java:7-114`, `j620.java:272-284`.
- Chữ thường, chữ có nền (`s4 == 1`), video (`1606/3`), link (`ftype=7/24`), sticker (`ftype=6`) và Profile Album (`ftype=23`) đều **không** hỗ trợ gắn nhạc trên UI/wire.
- **Sửa lỗi UI cũ**: `timeline.js` chỉ gửi `{id, enable_lyric}` khớp `PostSong` (`#[serde(deny_unknown_fields)]`).

### Kiểm chứng bổ sung

- Lần cập nhật tài liệu này chỉ đối chiếu thông tin tĩnh; **`rustc`/`cargo` chưa được chạy trong sandbox**, chưa biên dịch hoặc chạy test Rust, và chưa gửi bài thật.
