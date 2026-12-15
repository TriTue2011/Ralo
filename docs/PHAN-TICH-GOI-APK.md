# Phân tích gửi/nhận THOẠI và VIDEO của app Zalo Android (`libzrtc.so` / APK) đối chiếu với Ralo (PC, WebUI, macOS)

> **Phạm vi nguồn phân tích**:
> - **Zalo Android native `.so` (phiên bản `26.10.02`)**: `tham-khao/so-26-10-02/libzrtc.so` (kèm `*.ky-hieu-ten.txt`, `*.chuoi.txt`, `*.readelf.txt`), `libopus.so` (`1.5.2`), `libopenh264.so`, `libx264.so`, `libyuv.so`, `libzmedia.so`, `libznetwork.so`.
> - **Zalo Android Java (phiên bản `26.11.02`)**: `tham-khao/apk-26-11-02/java-dex*/sources/` (`PeerJNI.java`, `GroupCallPeerJNI.java`, `AndroidVideoCapturer.java`, `MediaCodecVideoEncoder.java`, `MediaCodecVideoDecoder.java`, `WebRtcAudio*.java`, `oq20.java`, `wxs.java`, `ovs.java`, `fxs.java`, `dws.java`, `avs.java`...).
> - **ZolaKit (iOS / macOS tham chiếu)**: `tham-khao/zolakit/Sources/ZolaKit/Call/`.
> - **Ralo (`zalo-rs`, nhánh `ralo-nen-1213`)**: `src/calls/` (`audio.rs`, `echo.rs`, `devices.rs`, `video.rs`, `h264.rs`, `browser_cam.rs`, `media.rs`, `udp.rs`, `twcc.rs`, `relay.rs`, `p2p.rs`, `srtp.rs`, `wire.rs`, `service.rs`, `trace.rs`), `src/rest/call_api.rs`, `src/rest/call_video.rs`, và `static/zalo/` (`call.js`, `call-video.js`, `lowlat.js`, `app.js`, `sse.js`).
>
> **Quy ước trung thực**: Mọi khẳng định trong tài liệu đều gắn bằng chứng `tệp:dòng`, tên ký hiệu C++/Java, hoặc địa chỉ/chuỗi trong `.so`. Các hằng số/ngưỡng chỉ nằm trong mã máy chưa dịch ngược hết được ghi rõ **`chưa xác định`** kèm tên hàm và địa chỉ trong `libzrtc.so` để dịch ngược bằng Ghidra.

---

## Mục lục

1. [Phần 1: Đường TIẾNG của app Zalo Android](#phần-1-đường-tiếng-của-app-zalo-android)
2. [Phần 2: Đường HÌNH của app Zalo Android](#phần-2-đường-hình-của-app-zalo-android)
3. [Phần 3: Thích nghi mạng & Vận chuyển](#phần-3-thích-nghi-mạng--vận-chuyển)
4. [Phần 4: Cấu hình máy chủ gửi về (`zrtc_config` / `callSetting` / `extendData`)](#phần-4-cấu-hình-máy-chủ-gửi-về-zrtc_config--callsetting--extenddata)
5. [Phần 5: Đối chiếu App ↔ Ralo hiện tại (Rust PC, WebUI, macOS/ZolaKit)](#phần-5-đối-chiếu-app--ralo-hiện-tại-rust-pc-webui-macoszolakit)
   - [5.1. Bảng so sánh thông số tổng hợp](#51-bảng-so-sánh-thông-số-tổng-hợp)
   - [5.2. Danh sách từng chênh lệch cụ thể gây giật, lag, câm, 0 khung](#52-danh-sách-từng-chênh-lệch-cụ-thể-gây-giật-lag-câm-0-khung)
   - [5.3. Truy ngược 3 hiện tượng đo thật (BAN-GIAO 05/12)](#53-truy-ngược-3-hiện-tượng-đo-thật-ban-giao-0512)
6. [Phần 6: Kế hoạch sửa xếp theo tác động (P0 → P1 → P2 → P3)](#phần-6-kế-hoạch-sửa-xếp-theo-tác-động-p0--p1--p2--p3)
   - [6.1. Các hạng mục sửa theo mức độ tác động](#61-các-hạng-mục-sửa-theo-mức-độ-tác-động)
   - [6.2. Phân tách kiến trúc: Lõi dùng chung vs PC vs WebUI vs macOS](#62-phân-tách-kiến-trúc-lõi-dùng-chung-vs-pc-vs-webui-vs-macos)
7. [Phụ lục: Các thông số `chưa xác định` & Lộ trình Ghidra / Đo bổ sung](#phụ-lục-các-thông-số-chưa-xác-định--lộ-trình-ghidra--đo-bổ-sung)

---

## Phần 1: Đường TIẾNG của app Zalo Android

Toàn bộ bộ máy thoại VoIP nằm trong `libzrtc.so` (liên kết động với `libopus.so` bản `1.5.2`, `libOpenSLES.so`, và lớp Java `WebRtcAudio*`).

### 1.1. Codec Opus, khung, bitrate, lấy mẫu & codec dự phòng

| Thông số | Cơ chế & Giá trị ở App Zalo Android | Bằng chứng |
|---|---|---|
| **Factory đăng ký** | Chỉ đăng ký `AudioEncoderOpus` và `AudioEncoderG711` (PCMU/PCMA). Có biểu tượng tĩnh `WebRtcIsac_*`, `G722`, `ComfortNoise` nhưng không đưa vào factory mặc định | `libzrtc.so`: `CreateBuiltinAudioEncoderFactory` (`0x74dc58` gọi `0x74dd4c`), `CreateBuiltinAudioDecoderFactory` (`0x74d9a8` gọi `0x74da9c`) |
| **Hồ sơ Opus 16 kHz (cấu hình cũ / mặc định tương thích)** | `pt=112`, `16000 Hz`, `pacsize=320` (20 ms), `1 kênh` (mono), `20 kbps` | `zrtc::AudioDevice::selectEncoderProfile` (`0x576654`, `.rodata` `@0x35cfac`); `ConstParams`: `AUDIO_ENCODE_SAMPLE_RATE_OLD=16000` (`0x3581fc`), `AUDIO_ENCODE_CHANNEL_OLD=1` (`0x358200`), `AUDIO_ENCODE_BITRATE_KBIT_OLD=20` (`0x358204`) |
| **Hồ sơ Opus 48 kHz** | `pt=113`, `48000 Hz`, `pacsize=960` (20 ms), `2 kênh` (SDP stereo), `32 kbps`; `AudioEncoderOpusConfig()` gốc đặt `48000 Hz`, `1 kênh`, `32 kbps`, `application=0 (kVoip)` | `selectEncoderProfile` (`.rodata` `@0x35d0a4`), `AudioEncoderOpusConfig::AudioEncoderOpusConfig()` (`0x74f114`) |
| **Thời lượng khung (ms/gói)** | Mặc định `20 ms`. SDP `SdpToConfig` hỗ trợ `10, 20, 40, 60, 120 ms` (quảng bá `minptime=10`). Nhưng hàm điều phối `zrtc::Utility::isFrameTimeValid(int)` chỉ nhận `20, 40, 60, 80, 100, 120 ms` (`1 <= ft <= 120 && ft % 20 == 0`). Khi dùng `dynamicFptime` (`voipFTimeWifi`, `voipFTime3G`), `Peer::adjustFptime` gọi xuống `Channel::SetFrameLength` | `0x755ef0` (`SdpToConfig`), `0x47b56c` (`isFrameTimeValid`), `0x500120` (`Peer::adjustFptime`), `0x57addc` (`AudioDevice::setEncodeFrameLength`) |
| **Bitrate & thích nghi** | Opus dải chuẩn `[6000, 510000] bps`, mặc định `32000 bps` (48 kHz) / `20000 bps` (16 kHz). Điều chỉnh động qua 2 lớp: WebRTC `AudioNetworkAdaptor` + GCC/BWE Zalo (`Peer::adjustBitrate` -> `AudioDevice::setEncodeBitrate`) theo các khóa `gccAudio*`, `audioBitrate`, `audioHDBw`, `audioHDTime` | `0x755d10`, `0x757fd8` (`EnableAudioNetworkAdaptor`), `0x500250` (`adjustBitrate`), `0x52e490` |
| **VBR / CBR & Complexity** | Mặc định **VBR** (`cbr_enabled = 0`); hỗ trợ bật CBR qua SDP `cbr=1`. `AudioEncoderOpusConfig` đặt `complexity = 5` (ngưỡng chuyển `12500 bps` ± `1500 bps`). Giá trị truyền từ JSON `opusComplex` vào `setEncodeOption`: `chưa xác định` | `0x74f114`, `0x7575c4` (`RecreateEncoderInstance`), `0x52de88`, `0x5775c0` (`setEncodeOption`) |
| **Codec dự phòng & Comfort Noise** | `receiveCodec` đăng ký `Opus (112, 113)`, `dummy (101)`, `PCMU (0, 8kHz)`, `PCMA (8, 8kHz)`, `CN (13 @ 8kHz, 121 @ 16kHz, 122 @ 32kHz)`, `L16 (100)` | `zrtc::AudioDevice::receiveCodec` (`0x57dcb8..0x57de3c`), `AUDIO_EMPTY_PAYLOAD_TYPE=101` (`0x358230`) |

### 1.2. DTX & FEC tiếng

1. **VAD & Opus DTX**:
   - Trong `zrtc::AudioDevice::_setChannelCodec` (`0x57aae8`), app gọi `Channel::SetVADStatus(false, 0, true)` (`0x57ac04`) và `Channel::SetOpusDtx(false)` (`0x57ac10`). `AudioEncoderOpusConfig()` cũng mặc định `dtx_enabled = 0`. Có hỗ trợ bật động qua `EnableOpusDtx`/`DisableOpusDtx`, SDP `usedtx=1`, và field trial `WebRTC-Audio-OpusAvoidNoisePumpingDuringDtx`.
2. **Opus In-band FEC & cập nhật tỷ lệ mất gói**:
   - `Peer::_handleStartCall` (`0x4fe538`) và `GroupCallPeer::_handleStartCall` (`0x53a768`) gọi `AudioDevice::enableFec(bool)` (`0x57d1a4`) -> `Channel::SetCodecFECStatus(bool)` (`0x57d280`), cấu hình từ khóa `inbandFEC` (`0x530ef4`).
   - Quảng bá SDP luôn chứa `useinbandfec=1` (`libzrtc.chuoi.txt`: `0x32d9d1`, `0x360a78`).
   - Khi nhận RTCP Receiver Report từ đối tác (`Peer::onReceiveAudioRtcp` `0x50fdc8`, `GroupCallPeer::onReceiveAudioRtcp` `0x53f374`), app lấy `fraction_lost` (`[0..255]`), đổi ra `%`, rồi `AudioDevice::setAudioLossRate` (`0x57d9e0`) kẹp vào **`[0, 40]%`** và truyền xuống **`WebRtcOpus_SetPacketLossRate`** (`0x7577e4`). Nhờ vậy, Opus encoder chỉ nhúng thêm redundancy FEC khi mạng thật sự có mất gói (không lãng phí băng thông khi mạng sạch, và tự bật/tăng độ dự phòng khi mất gói).
3. **NACK âm thanh & `PeerJNI_zrtc_call_config_set_fec_type`**:
   - **Audio NACK**: Bật qua `ConstParams::AUDIO_NACK_ENABLE = 1` (`0x358208`) -> `Channel::SetNACKStatus(..., 50)` (`0x57abf0`), có khóa `audioNack`, `audioNackLimitResendRatio`, `audioNackMaxBurstLossAllowMs`.
   - **`PeerJNI_zrtc_call_config_set_fec_type`**: Java (`oq20.java:192-203`, `wxs.java:446, 625`) đọc `"fec": {"enable": <int>}` truyền vào `PeerJNI_zrtc_call_config_set_fec_type` (`0x461450`), ghi `int` vào `CallConfig + 48` (mặc định `0`). Tuy nhiên trong `Peer::_initCallConfig` / `makeCall` / `incomingCall` / `parseCallConfig` chưa thấy đọc `CallConfig + 48` trực tiếp (`chưa xác định` xem có đọc qua nhánh phụ nào bằng Ghidra hay là cờ legacy).
   - **Audio RED / ULPFEC / FlexFEC / Opus DRED**: Không dùng Audio RED, không có FlexFEC, `Peer::onSendAudioFec` (`0x50ff30`) chỉ đếm thống kê. Dù `libopus.so` (`1.5.2`) có biên dịch `dred_encoder.c`, `libzrtc.so` có `0` tham chiếu tới `opus_dred_*` → **không dùng DRED**.

### 1.3. Bộ đệm rung (NetEq) & Che mất gói (PLC)

1. **WebRTC NetEq đầy đủ (`NetEqImpl`, `DelayManager`, `DecisionLogic`, `Accelerate`, `PreemptiveExpand`, `BackgroundNoise`, `ComfortNoise`)**:
   - **Cấu hình gốc `NetEq::Config` (`0x74f360`)**: `sample_rate_hz = 48000`, `max_packets_in_buffer = 200` (4 giây @ 20 ms; bị ghi đè qua `JITTER_AUDIO_DELAY_MAX_MS = 200` tại `0x3581c4` / `audioJitterMax`), `min_delay_ms = 0`, `max_delay_ms = 0`, `enable_fast_accelerate = false`, `enable_rtx_handling = false`, `nack_max_burst_loss_allow_ms = 0` (đều cho phép ghi đè từ `ZRtcConfig`: `minAudioDelayMs`, `maxAudioDelayMs`, `audioFastAccelarate`, `audioNackMaxBurstLossAllowMs` trong `AudioDevice::initialize` `0x576b34..0x576b84`).
   - **Tính độ trễ đích thích nghi (`DelayManager::Config`, `0x75c4e4`)**: `quantile = 0.95` (`0x355690`), `forget_factor = 0.983` (`0x355698`), `start_forget_weight = 2.0`, `resample_interval_ms = 500`, `use_reorder_optimizer = true`, `reorder_forget_factor = 0.9993`, `ms_per_loss_percent = 20` (ngưỡng trần `200`).
   - **Co giãn tốc độ phát không đổi cao độ (`DecisionLogic::Config`, `0x75adc4`)**: `deceleration_target_level_offset_ms = 85`, `packet_history_size_ms = 2000`, `cng_timeout_ms = 1000`. Khi buffer tụt thấp hơn đích, `PreemptiveExpand` (`0x771a78`) kéo dãn êm; khi buffer dâng cao sau jitter spike, `Accelerate` (`0x7696f0`) tăng tốc nén êm để kéo độ trễ về mức đích mà không cắt cụt từ.
2. **Che mất gói (PLC) đa tầng**:
   - **Không có** symbol `WebRtcOpus_DecodePlc` kiểu cũ; thay vào đó `AudioDecoderOpusImpl::GeneratePlc` (`0x755558`) kiểm tra cờ `opusDeepPlc` (`this + 28`, mặc định cấu hình từ JSON `opusDeepPlc` tại `0x52deb0`) rồi gọi `WebRtcOpus_Decode(inst, nullptr, 0, output, ...)` (`0x75a594`) → kích hoạt **`opus_decode(..., data=NULL, len=0)`** trong `libopus 1.5.2`, nơi đã tích hợp **LPCNet / FARGAN neural PLC** (`lpcnet_plc.c`, `fargan.c`, trọng số `plc_gru1_*`/`plc_gru2_*`/`plc_dense_*` trong `libopus.chuoi.txt`).
   - **Giải mã In-band FEC khi mất gói trước**: `AudioDecoderOpusImpl::DecodeRedundantInternal` (`0x755464`) gọi `WebRtcOpus_PacketHasFec` (`0x75a7d4`) → nếu gói `N+1` có nhúng FEC cho gói `N` bị mất, gọi `WebRtcOpus_DecodeFec` (`0x75a6e0` → `opus_decode(..., decode_fec=1)`).
   - **NetEq `DoCodecPlc` / `DoExpand` / `DoMerge`**: Nếu không có cả gói lẫn FEC, `NetEqImpl` gọi `DoCodecPlc` (`0x7623e8`) hoặc `DoExpand` (`0x762548`) → nối mượt bằng `Merge::Process` (`0x76f10c`) khi gói kế tiếp tới. Nếu mất nhiều khung liên tiếp, `Expand::TooManyExpands` (`0x76b50c`) và `Expand::Muted` (`0x76b588`) giảm dần biên độ về nhiễu nền `BackgroundNoise` thay vì ngắt câm đột ngột thành 0.

### 1.4. Tiền xử lý âm thanh (APM) & Lớp phần cứng Android

1. **APM trong `webrtc::AudioProcessingImpl` (`0x6036b4`)**:
   - **AEC / AECM**: Có `EchoCancellationImpl` (`0x603a3c`) và `EchoControlMobileImpl` (`0x603a60`). **Không có AEC3** (`EchoCanceller3` = 0 kết quả). `AudioDevice::_audioEngineInitSoftwareAEC` (`0x57f9a8`) chọn `AEC` hoặc `AECM` theo cờ `aecForMobile` (`aecmInternalRouting`).
   - **NS (Noise Suppression)**: `NoiseSuppressionImpl` (`0x603b3c`, dùng `WebRtcNs_*` với mức `0..3` từ `audioNSLevel`) + `TransientSuppressor` (`0x604994`). *(Lưu ý: `rnnoise` weights trong `libzrtc.so` thuộc `webrtc::rnn_vad` dùng cho `GainController2`, không phải bộ lọc NS).*
   - **AGC1 / AGC2 & HPF**: Có cả `GainControlImpl` (`AGC1`: AdaptiveAnalog/AdaptiveDigital/FixedDigital) và `GainController2` (`AGC2`: `AdaptiveAgc` + `rnn_vad`), cùng `HighPassFilterImpl` (`0x603aa0`) và `VoiceDetectionImpl` (`0x603b70`).
   - **Chính sách HW vs SW (`_audioEngineInitialize`, `0x57712c`)**: Nếu bật `audioHwEngine`, khởi tạo HW AEC/AGC/NS (`_androidInitAudioEngineHardware`); nếu `audioHwEngineFallback` bật, chỉ kích hoạt phần mềm cho thành phần mà phần cứng không đáp ứng được (tránh chạy chồng 2 tầng AEC/NS gây méo tiếng).
2. **Tầng thu/phát Android**:
   - `AudioDeviceModuleImpl::CreatePlatformSpecificObjects` (`0x640578`) hỗ trợ 3 chế độ `audioDeviceLayer`: Layer `5` (Java `AudioRecordJni` + `AudioTrackJni`), Layer `6` (`OpenSL ES`), Layer `7` (Java Record + OpenSL ES Play). **Không dùng AAudio**.
   - Java `WebRtcAudioRecord.java`: PCM16 mono, `CALLBACK_BUFFER_SIZE_MS = 10`, mặc định `AudioSource.VOICE_COMMUNICATION (7)` (`:138-140`), luồng ưu tiên `-19`; `WebRtcAudioTrack.java`: `STREAM_VOICE_CALL (0)`, luồng ưu tiên `-19`; `WebRtcAudioConfig.java:5-7` mặc định chặn UUID AOSP HW AEC/NS/AGC trừ khi whitelist; `uv2.java` quản lý `AudioManager.MODE_IN_COMMUNICATION (3)`, loa ngoài và Bluetooth SCO.

---

## Phần 2: Đường HÌNH của app Zalo Android

### 2.1. Codec, thứ tự ưu tiên HW/SW, Profile/Level & Payload Type

| Hạng mục | Cơ chế & Giá trị ở App Zalo Android | Bằng chứng |
|---|---|---|
| **Codec hỗ trợ** | `MediaCodecVideoEncoder` (`Java`) ánh xạ H.264 (`video/avc`) & H.265 (`video/hevc`), `initEncode` chỉ nhận `H265(2)` hoặc mặc định `H264`; `MediaCodecVideoDecoder` nhận `H264(1)`, `H265(2)` (và overload `VP8(3)`, `VP9(4)`) | `MediaCodecVideoEncoder.java:18-24, 854-855`; `MediaCodecVideoDecoder.java:800-820, 1176-1186` |
| **Thư viện SW video** | `libopenh264.so` dùng cho **cả mã hóa và giải mã** (`OpenH264SvcEncoder`, `OpenH264SmcEncoder`, `OpenH264SvcDecoder`); `libx264.so` dùng cho **cả `libzrtc.so` (`X264EncoderImpl`, `X264SmcEncoderImpl`) lẫn `libzmedia.so`** | `libzrtc.readelf.txt:6,8`; `0x6affdc`, `0x6aa6e8`, `0x6ae650`; `libzmedia.readelf.txt:15,17` |
| **Ưu tiên HW → SW** | **Encode**: thử `zrtc::MediaCodecVideoEncoder` (HW: whitelist `OMX.MTK.`, `OMX.qcom.`, `OMX.Exynos.`; blacklist `OMX.GOOGLE.`, `C2.ANDROID.`, `OMX.SEC.`) trước; lỗi hoặc slow → fallback sang SW (`X264` / `OpenH264`). **Decode**: ưu tiên `MediaCodecDecoder` (HW); nếu lỗi kéo dài/lỗi codec → `fallbackDecoderToSoftware` sang `H264Decoder`/`H265Decoder` (`OpenH264`) | `0x48fd0c..0x490040`, `0x49217c`, `0x493790`, `0x6a7f6c..0x6a8100`, `0x4937c4`; `MediaCodecVideoEncoder.java:156-171` |
| **Profile / Level H.264** | `X264EncoderImpl::InitEncode` mặc định **`baseline` (`0x32552a`), Level `3.1` (`31 = 0x1f`)**; `MediaCodecVideoEncoder` nhận bảng profile `{1,2,8,...}` và level `{16,256,512,...}` từ native | `0x6ae650`, `.rodata` `0x369f38`; `MediaCodecVideoEncoder.java:167-168, 951-963` |
| **Payload Type (PT)** | `CallController::_getVideoCodecSupport()` mặc định `"h264": 97`. `ConstParams`: `VIDEO_H265_PAYOADTYPE = 123`, `VIDEO_H265_KEY_PAYOADTYPE = 121`, `VIDEO_H265_DELTA_PAYOADTYPE = 122`, `VIDEO_RED_PAYLOAD_TYPE = 118`, `VIDEO_FEC_PAYLOAD_TYPE = 119`, `VIDEO_EMPTY_PAYLOAD_TYPE = 101`. `VCMCodecDataBase`: `H264/VP8/VP9 = 100`, `H265 = 123` | `0x4b378c..0x4b37c8`, `0x358220..0x35823c`, `0x48e4fc`, `0x6a6980` |
| **RTX Payload Type** | Hàm `SetRtxPayloadType` có trong code WebRTC nhưng **không có caller**; cả `VideoRtpRtcp::_create` và `BitrateController::Apply` đều gọi `SetRtxSendStatus(0)` → **không dùng RTX riêng cho NACK** | `0x5c8294`, `0x4f84f4` |

### 2.2. Thang chất lượng theo bậc & Xoay khung hình

Trong `zrtc::BandwidthProfileManager::_init()` (`0x503b0c..0x504bbc`), `libzrtc.so` định nghĩa sẵn **bảng Profile bậc thang** (`[Id, Bitrate, Fps, res, audioBitrate]`):
- **SW encoder**: dùng **9 bậc (Id 1..9)**.
- **HW encoder**: dùng **16 bậc (Id 1..16)**.

| Bậc (Id) | Bitrate Video (kbps) | FPS | Độ phân giải cạnh ngắn (`res`) | Bitrate Audio (kbps) | Ghi chú |
|---|---|---|---|---|---|
| **1** | 30 | 8 | 240 | 32 | SW + HW |
| **2** | 100 | 10 | 240 | 32 | SW + HW |
| **3** | 200 | 10 | 240 | 32 | SW + HW |
| **4** | 300 | 15 | 360 | 32 | SW + HW |
| **5** | 400 | 15 | 360 | 64 | SW + HW |
| **6** | 500 | 20 | 360 | 64 | SW + HW |
| **7** | 600 | 24 | 360 | 64 | SW + HW |
| **8** | 700 | 24 | 360 | 64 | SW + HW |
| **9** | 800 | 24 | 360 | 64 | SW + HW (trần SW mặc định) |
| **10..16** | 900, 1000, 1100, 1200, 1300, 1400, 1500 | 30 | `0` (không ép giảm) | 64 | Chỉ HW |

- **Bắt đầu / Min / Max**: `VideoSetting()` (`0x472f90`, `.rodata` `0x355ba0`) đặt `(max=1500, start=200, min=200 kbps, maxFps=30)`, `(1280x720)`; `ConstParams::X264_MAX_BITRATE = 1800`, `VIDEO_ENCODE_RESOLUTION = 360` (`0x3581e0`, `0x35821c`). Capture Android chọn trong `[360, maxRes]` ưu tiên `16:9` → `4:3` → `3:2` (`AndroidVideoCapturer.java:24, 148-190`).
- **Hysteresis hạ/tăng bậc (`estimateProfile` `0x504e84`)**:
  - **Hạ bậc**: chỉ hạ khi `target_bitrate < current->bitrate - (num_decreases + 1) * 200` (bước đệm chống dao động `200 kbps` tăng dần theo số lần giảm).
  - **Tăng bậc**: chỉ tăng khi `target_bitrate > current->bitrate` VÀ thỏa `JobTimer` / `stableTime` cùng bộ đếm ổn định `AtomicI32` vượt ngưỡng (giá trị `stableTime` từng bậc: `chưa xác định`, xem Phụ lục).
- **Xoay khung hình (CVO `urn:3gpp:video-orientation`)**: Chuỗi extension có trong WebRTC nền (`0x360c4c`) nhưng `VideoRtpRtcp::_create` (`0x5c8150`) không kích hoạt CVO và `SetReceiveVideoRotationStatus` không có caller. App **xoay pixel trước khi encode / khi render** qua `AndroidTextureBuffer::CropScaleAndRotate` (`0x4654ec`), `I420Buffer::Rotate` (`0x746cd0`, gọi từ `0x58be50`), `zrtc::convertRotation` (`0x58b714`).

### 2.3. Khung khoá (IDR), PLI/FIR, NACK, Video FEC & Đóng gói RTP

1. **Chu kỳ Keyframe & SPS/PPS**:
   - `MediaCodecVideoEncoder` nhận `i-frame-interval = 300` (**300 giây**!) từ native (`0x4a071c` → `MediaCodecVideoEncoder.java:950`), `ConstParams::VIDEO_KEY_FRAME_AUTO_GEN = 1` (`0x358219`, 1-byte `bool`), riêng livestream đặt `LIVE_STREAM_MODE_INTRA_FRAME_INTERVAL_MS = 2000 ms` (`0x3581e4`). Tức trong cuộc gọi P2P/1-1 với `MediaCodec`, app đặt chu kỳ IDR dài `300 s` để tiết kiệm băng thông, chỉ tạo IDR mới sớm hơn khi đầu nhận gửi PLI hoặc khi khởi tạo/đổi encoder.
   - `MediaCodecVideoEncoder.java:690-736` lưu `BUFFER_FLAG_CODEC_CONFIG` vào `configData` và **tự động chèn SPS/PPS/VPS trước mọi khung IDR** (`flags & 1 != 0`). Chu kỳ keyframe/repeat-headers cụ thể trong `X264EncoderImpl`/`OpenH264SvcEncoder`: `chưa xác định` (xem Phụ lục).
2. **Xin khung khoá (PLI / FIR / SLI / RPSI)**:
   - `ModuleRtpRtcpImpl` (`0x71da58`) mặc định `key_frame_request_method_ = 0` (**RTCP PLI `PT=206, PSFB FMT=1`**, dựng tại `RTCPSender::BuildPLI` `0x706bfc`). Nhánh FIR (`PSFB FMT=4`, `0x706d3c`) có sẵn nhưng không bật mặc định; SLI (`0x706ea4`) chỉ gửi khi decoder trả mã `-12`.
   - Khoảng cách giữa các lần xin PLI: timer `VideoReceiver` chạy chu kỳ **`500 ms`** (`0x6e1c18`), kết hợp `Peer::onWebRtcJitterKeyFrameReq` (`0x508998`) lọc khoảng cách tối thiểu `[Peer + 928]` (giá trị config nạp vào `+928`: `chưa xác định`).
3. **RTCP NACK (`RTPFB FMT=1`) — Khác biệt sống còn so với Ralo**:
   - `ConstParams::VIDEO_NACK_ENABLE` (`0x358218`, 1-byte `bool`) mang giá trị `0`, nhưng `VideoRtpRtcp::_create` vẫn gọi thẳng `ViEReceiver::SetNackStatus(true, 50)` (`0x5c8324`) nên Video NACK RX luôn bật vô điều kiện cùng `RTCPSender::BuildNACK` (`0x707434`).
   - Phía TX lưu **`600` gói gần nhất** trong `RtpPacketHistory` (`SetStorePacketsStatus(true, 600)` tại `0x5c8260`), truyền lại trực tiếp cùng SSRC/PT (không dùng RTX SSRC/PT riêng).
   - Phía RX (`WebRtcVideoCoding::_init` `0x490934` → `VCMJitterBuffer::SetNackSettings(50, 250, 1000)` tại `0x6ed0c8`):
     - Chu kỳ kiểm tra NACK: **`10 ms`** (`0x6e1bf4`)
     - Giới hạn danh sách NACK: **`50` gói** (`max_nack_list_size`)
     - Tuổi gói tối đa còn xin NACK: **`250` gói** hoặc **`1000 ms`** (`JITTER_VIDEO_NACK_MIN_DELAY_MS = 10`, `JITTER_VIDEO_NACK_MAX_DELAY_MS = 1000`, `JITTER_VIDEO_DELAY_MAX_MS = 2000` tại `0x3581c0..0x3581cc`).
4. **Video FEC**:
   - Có sẵn code `Ulpfec` + `RED` (`VIDEO_RED_PAYLOAD_TYPE = 118`, `VIDEO_FEC_PAYLOAD_TYPE = 119`, `FEC_VIDEO_ENALBE = 1` tại `0x3581d0`, đăng ký ở `0x5c8494`, `VideoRtpRtcp::enableFec` tại `0x5c98bc`). Tuy nhiên `Peer::onWebRtcFecReq` (`0x5095c0`) và `GroupCallPeer::onWebRtcFecReq` (`0x53e1d4`) đều là **`ret` (no-op)** và không tìm thấy caller trực tiếp tới `enableFec` trong `.text` (cần Ghidra kiểm tra xref `0x5c98bc`). Không có `Flexfec`.
5. **Đóng gói RTP & Xử lý mất gói khi giải mã**:
   - `RtpPacketizerH264` (`0x710c90..0x7116f8`, đối ứng `RtpDepacketizerH264` `0x710c64`): hỗ trợ Single NAL (`type 1..23`), STAP-A (`24`), FU-A (`28 = 0x1c`), **VÀ chế độ ZRTP riêng (`type == 7`, khi `packetMode = 1`)** đóng thẳng `PacketizeFuA` lên toàn bộ buffer Annex-B không tách NALU; đồng hồ `90000 Hz`, bật bit Marker `M=1` ở gói cuối (`0x7116f8`).
   - **Cỡ gói tối đa (MTU)**: `sZrtcMaxPacketSize` khởi tạo **`1400` bytes** (`0x886cb8`), khi chạy tính `min(1400, base_mtu - getSrtpOverhead())` (`Peer::_initZrtcConfig` `0x4fc70c`).
   - **Xử lý mất gói khi giải mã**: dùng **`webrtc::VCMJitterBuffer`** (`0x6e9d18`) + `VCMFrameBuffer`, cho phép đợi NACK hồi phục gói thiếu trong giới hạn `1000 ms` (`max_incomplete_time_ms`) / `2000 ms` (`JITTER_VIDEO_DELAY_MAX_MS`). Mặc định đặt `SetDecodeErrorMode(kSelectiveErrors = 2)` (`0x49091c` → `0x6e2b28`). Trong `OpenH264SvcDecoder::InitDecode` (`0x6b03bc`), `TagSVCDecodingParam.eEcActiveIdc` (offset `+16`) giữ bằng **`0` (`ERROR_CON_DISABLE`)** — tức tắt che lỗi OpenH264, còn nếu frame thiếu gói gây decode lỗi (`ret < 0`), `VideoReceiver::Decode` (`0x6e3674`) đặt cờ gửi **PLI** ở chu kỳ `500 ms`, và `HandleTooLargeNackList` (`0x6eda34`) xả bỏ frame cũ cho tới keyframe kế tiếp khi danh sách NACK > 50 gói. Phía lỗi phần cứng, `OnDecoderError` (`0x493df8`) gộp đếm lỗi theo chu kỳ tối thiểu `5000 ms` (`0x1388` tại `0x493eec`) và phát sự kiện lỗi; khi kích hoạt chuyển phần mềm, `fallbackDecoderToSoftware` (`0x4937c4`) chuyển sang OpenH264 SW decoder ngay trong cuộc gọi.

---

## Phần 3: Thích nghi mạng & Vận chuyển

### 3.1. Ước lượng băng thông (BWE) & Kiểm soát nghẽn (GCC / TWCC / REMB / SCReAM)

> **Lưu ý về `libznetwork.so`**: `libznetwork.so` (`NativeSocket`, `NativeHttp`, `NativeE2ee`, `zproto`) phục vụ socket/HTTP/E2EE nhắn tin chung; **toàn bộ tầng vận chuyển & BWE VoIP nằm trong `libzrtc.so`**.

1. **Chế độ điều khiển (`zrtc::Peer::_maybeInitCongestionController`, `0x46a01c`)**: Chọn theo `gccMode` (tắt hoàn toàn ở cuộc gọi thoại thuần nếu `gccAudio == 0`):
   - `kModeOrgREMB`: REMB cổ điển (`RemoteBitrateEstimatorAbsSendTime`, `RTCPSender::REMB`, `zrtc::SendSideBandwidthEstimator` `0x59a80c`, `ServerRtcpReceiver` `serverRemb`). Không có `RembThrottler`.
   - `kModeNewSSCC`: **`webrtc::cc::SendSideCongestionController`** (`0x68eb68`) + `ReceiveSideCongestionController` (`0x68d730`) + **`TWCC`** (`TransportFeedbackAdapter` `0x6a2714`, `RemoteEstimatorProxy` `0x6a1e2c`: `kBackWindowMs=500`, `kMinSendIntervalMs=50`, `kMaxSendIntervalMs=250`, `kDefaultSendIntervalMs=100` tại `.rodata` `0x369bc4..0x369bd0`).
   - `kModeHybrid` (`"ZAVI kModeHybrid!"`).
2. **GCC + Tùy biến của Zalo (`improveBWE2306`)**:
   - Đầy đủ chuỗi GCC chuẩn: `DelayBasedBwe` (`0x676c44`), `TrendlineEstimator` / `TrendlineEstimator2` (`0x686528`, `0x687608`), `AimdRateControl` (`0x677c84`), `LossBasedBandwidthEstimation` (`0x6858f0`), `GoogCongestionWindow` (`0x678c78`), `ProbeController` (`0x681484`), `AlrDetector` (`0x676ac8`), `BitrateProber` (`0x68a044`).
   - Zalo mở rộng thêm: `ActiveRapidMode()` (`0x690f74`, dùng sau roaming/mất mạng), `SetDynamicCwnd`, `SetEnableRobustThroughputEstimator`, `SetAckBitrateEstimatorWindowMs`, `AimdRateControl::SetTotalHoldToIncBw`, `SetInputLimitThreshold`, `SetFps`, cùng field trials (`WebRTC-SendSideBwe-WithOverhead`, `WebRTC-BweLossExperiment`, `WebRTC-AdaptiveBweThreshold`, `WebRTC-BweBackOffFactor`).
   - Có thêm các hằng `SCREAM_BWE_*` trong `.rodata` (`0x3581a4..0x3581b8`): `VIDEO_STREAM_ID=1`, `AUDIO_STREAM_ID=2`, `BEGIN_ESTIATE_TIME_MS=5000`, `AUDIO_STREAM_ENABLE=0`, `ESTIMATE_TO_BW_RATE=1.0`, `REVERSE_BW_KBIT=100`.

### 3.2. Pacer (`PacedSender`)

- Không dùng `TaskQueuePacedSender` hay `RoundRobinPacketQueue`. Dùng **`zrtc::PacedSenderImpl`** (`0x5a7030`) bọc `webrtc::cc::PacedSender` (`0x688550`) / `webrtc::PacedSender` (`0x6a37cc`), chạy trên luồng riêng **`[ZRTC]PacerThread`** và `[ZRTC]RtpSendTaskQueue` (`.chuoi.txt:24463, 25517, 28329`).
- **Hệ số pacing & giới hạn hàng đợi** (xác minh trực tiếp `.rodata` tại `0x35e058..0x35e060`, `0x368ca8..0x368cb0`, `0x369c38..0x369c40`):
  - **`kDefaultPaceMultiplier = 2.5`** (tốc độ xả tối đa bằng `2.5×` băng thông ước lượng — ghi đè động qua `gccPacingFactor`).
  - **`kMaxQueueLengthMs = 2000 ms`**.
- **Padding & Probing**: Hỗ trợ phát gói padding giữ tốc độ/probe (`gccPadding`, `paddingRatio`, `minPaddingPacketSize`, `SendPadding` `0x5a7f24`).
- **Ưu tiên thoại trước hình**: Có `webrtc::VoicePacing` (`0x65dc9c`), mọi gói qua `RTPSender::SendToNetwork(..., Priority)` (`0x72a0a0`) → `PacketQueue::Comparator` (`0x68bab0`), đảm bảo audio không bị nghẽn sau hàng đợi video I-frame.

### 3.3. Hạ/tăng chất lượng thiết bị & bảo toàn đường tiếng

- `zrtc::BitrateController` (`0x4f7cbc`) kết hợp `webrtc::BitrateAllocator` (`0x665bf8`) + `webrtc::QualityScaler` (`0x6dbd44`, theo dõi QP/framerate/dropped frames).
- **Cắt video khi BWE quá thấp**: Khi BWE tụt dưới ngưỡng (`gccSuspendVideoLowBitrate`, `vieSuspendTimeMs`, `vieResumeTimeMs`), `checkSuspendSendVideo2` (`0x5c9d24`) **tạm dừng gửi video** để nhường toàn bộ băng thông cho thoại, rồi tự mở lại khi BWE hồi phục.
- **Chống overshoot/undershoot & quá tải thiết bị (`zrtc::VideoQualityController` `0x482b14`)**: Theo dõi `videoEncodeTime`, `videoDecodeTime`, `isSlowEncode` (từ `encodeSlow` cmd 401/402), phát hiện `BitrateOvershoot`/`BitrateUndershoot` (`ResetEncoder`), và tự đổi codec (`X264` ↔ `MediaCodec` ↔ `H265`) hoặc tuân theo giới hạn độ phân giải phía đối tác (`getPartnerResolutionLimit`, `group_call_peer_request_video_quality`).

### 3.4. Đổi Relay / P2P, Giữ kết nối, Chuyển mạng & SRTP

1. **ZRTP Relay + P2P Hybrid**:
   - Relay qua `zrtc::ZRTPConnector` (`0x517f9c`) & `zrtc::ZRTPChanger` (`0x5137a0`) hỗ trợ **UDP / TCP / TLS / IPv6** (`relay_udp`, `relay_tcp`, `relay_tls`). Có cơ chế đổi relay server giữa cuộc gọi (`zrtc_peer_call_change_ZRTP` <-> `voiceRequestChangeZRTP`, `0x4f6454`) và tự chuyển sang **Relay TCP** khi UDP hỏng (`ZRTPConnector_CalleeRequestNewServerTCP` `0x4c5a14`, `timeTryTCP`).
   - P2P qua `CallP2PController1` (`0x4f12a0`) / `CallP2PController2` (`0x4e67b4`) + `cricket::BasicIceController` (`0x571048`): trao đổi STUN + host/local candidates qua `extendData`, đo echo rating (`P2Pv2`), nâng cấp sang P2P (`ice_checkSwitchConnection` `0x4f64d4`) và fallback lại Relay nếu P2P suy giảm (`P2P_ICECheckAndSwitchRelayConnection` `0x4ce80c`).
2. **Keepalive**:
   - Signaling 1-1 (`bvs.java:67-77`): `IVoipZalo.pingCall11` theo `pingInterval * 1000 ms` (mặc định `0` nếu server không gửi).
   - Signaling nhóm (`ows.java:411-493`, `oq20.java:31-32, 135, 1873`): `IVoipZalo.groupPing` theo `"interval"`, mặc định **`5000 ms`**, timeout **`45000 ms`** (`450000 ms` ở cmd 457).
   - Transport keepalive (`BasicIceController::CalculateActiveWritablePingInterval` `0x572538`, khóa `pingAlivePeriod`, `echoCallPeriod`, `periodEchoBeforeCall`): chu kỳ ms cụ thể `chưa xác định` (xem Phụ lục).
3. **Chuyển mạng (Wi-Fi ↔ 4G)**:
   - `ZaloReceiver.java` bắt broadcast mạng → `PeerJNI.zrtc_peer_network_change` → `Peer::networkChange` (`0x502640`) & `CallCallback.getNetworkType()` (`WIFI=1`, `MOBILE_3G/4G/5G=2`, `MOBILE_2G=3`).
   - Có **backup cellular ping pipes** (`NetworkPorts::CreateBackupCellcularPingPipes` `0x4a3b90`, `iceSwitchCellcular`) và chế độ roaming (`roamingResetSocket`, `Active rapid mode after roaming success` để thăm dò lại BWE ngay khi đổi mạng).
4. **SRTP**: `zrtc::SrtpTransport` (`0x5d1f78`) dùng `libsrtp` (`AES-CM + HMAC-SHA1`, có cả AEAD & null cipher cho `recordPacket`), hỗ trợ `srtpMode`, `srtpKey`, `srtpRTCP`, `srtpNoSeq`, `audSrtpNoSeq`.

---

## Phần 4: Cấu hình máy chủ gửi về (`zrtc_config` / `callSetting` / `extendData`)

Signaling server gửi cấu hình qua các bản tin cmd **`401`/`402`** (tạo/nhận 1-1), **`412`** (nâng cấp video), **`447`** (cập nhật `zrtcConfig` giữa cuộc gọi), và **`450`/`457`/`465`/`471`/`4511`** (cuộc gọi nhóm), truyền xuống `libzrtc.so` qua `PeerJNI` (`zrtc_call_config_set_config_json`, `zrtc_call_config_set_zrtc_config_json`, `zrtc_peer_update_zrtc_config_in_call`, `group_call_peer_update_server_config`).

> **Trạng thái giá trị mặc định**: Ngoài các khóa đọc trực tiếp ở tầng Java (đã ghi rõ giá trị mặc định bên dưới), toàn bộ giá trị mặc định khởi tạo trong `zrtc::ZRtcConfig::init()` (`0x52cf98`), `GroupZRtcConfig::init()` (`0x567e50`) và `EncodeConfig::fromJson` (`0x485dd0`) nằm trong code/rodata C++ nên ghi **`chưa xác định`** nếu chưa đọc hết qua Ghidra.

### 4.1. Khóa JSON tầng Signaling Java (`oq20.java`, `wxs.java`, `fxs.java`, `ovs.java`, `dws.java`)

| Khóa JSON | Vị trí trong cấu trúc | Kiểu | Tác dụng | Giá trị mặc định (khi thiếu) |
|---|---|---|---|---|
| `zrtc_config` / `zrtcConfig` | Root 401/402/447 | JSONObject / String | Cấu hình chi tiết `ZRtcConfig` (BWE, pacer, codec, NetEq, APM, P2P...) | `null` (`oq20.java:1172-1180`, `1141`) |
| `settings` | Root 401/402/465 | JSONObject / String | Truyền vào `zrtc_call_config_set_config_json` (`logDebug`, `supportCallBusy`, `supportResumeCall`, chèn `isSlowEncode`/`resSlowEncode`) | `supportCallBusy=false`, `supportResumeCall=true`, `logDebug=0` (`oq20.java:1092-1112`) |
| `callSetting` | Root 457/465 | JSONObject | Gồm `showDebugInfo`, `session`, `logDebug` | `logDebug=false` (`oq20.java` `A/B/Y`) |
| `extendData` | Root 402 | String JSON | Dữ liệu đàm phán từ peer: `callType`, `extraInfo`, `supportCallBusy`, `srtpMode`, `srtpKey`, `p2p`, `sP2P`, `video.codec`, `serverAddr`, `gcc*` | `""` (`oq20.java:883-902`) |
| `fec` | Root 401/402 | `{"enable": int}` | Truyền vào `zrtc_call_config_set_fec_type` | `0` (`oq20.java:192-203`) |
| `video` | Root 401/402 | `{"enable": int}` | Truyền vào `zrtc_call_config_set_support_video_call` | `0` (`oq20.java:1158-1170`) |
| `changeZRTP` | Root 401/402 | `{"enable": int}` | Cho phép đổi ZRTP server giữa cuộc gọi (`zrtc_call_config_set_enable_change_ZRTP`) | `0` (`oq20.java:995-1004`) |
| `encodeSlow` | Root 401/402 | `[int, int, String, int]` | Khớp thiết bị chậm → chèn `"isSlowEncode":1`, `"resSlowEncode":arr[3]` | Không chèn (`oq20.java:378-383`, `wxs.java:451-452`) |
| `deviceSampleRate` | Root 401/402 | int (Hz) | Nếu `!= 0` → `WebRtcAudioUtils.setDefaultSampleRateHz` | `0` (mặc định `16000 Hz` tại `WebRtcAudioUtils.java:11,60-66`; `wxs.java:514`) |
| `pingInterval` | Root 401/402 | int (giây) | Chu kỳ `pingCall11` (ms = `pingInterval * 1000`) | `0` (tắt ping nếu không gửi, `oq20.java:939,986`, `ovs.java:2466`) |
| `interval` / `pingTimeout` | Root 457/465/4511 | int (ms) | Chu kỳ `groupPing` & timeout phòng nhóm | `interval=5000 ms`, `pingTimeout=45000 ms` (`450000` ở 457, `oq20.java:31-32,135,1873`) |
| `enableFixEGLContext` / `vidFilter` | Bên trong `zrtc_config` (Java đọc trước) | bool / JSONObject | Fix EGL context & bộ lọc camera (`ev`) | `enableFixEGLContext=false`, `vidFilter={"enable":2,"ev":1.07}` (`wxs.java:534`, `ovs.java:72-73`) |
| `maxWidth`, `maxHeight`, `muteAudio`, `startCamera` | `group_call_peer_init_meeting` | int | Khởi tạo cuộc gọi nhóm | `maxWidth=480`, `maxHeight=0` (`fxs.java:244-250`) |

### 4.2. Toàn bộ khóa JSON trong `zrtc_config` / `settings` (`libzrtc.chuoi.txt`)

- **BWE / GCC / Pacer**: `gccMode`, `gccAudio`, `gccAudioMinBitrate`, `gccAudioStartBitrate`, `gccAudioMaxBitrate`, `gccAudioDfs`, `gccVideoBaw`, `gccPadding`, `gccPacingFactor`, `paddingRatio`, `minPaddingPacketSize`, `gccProbing`, `gccCwndMs`, `gccRapidMode`, `gccSuspendVideoLowBitrate`, `gccOverheadNack`, `gccSVLR`, `gccSVLB`, `forceReInitCC`, `improveBWE2306`, `improveBWE2306_NIA`, `improveBWE2306_RTE`, `improveBWE2306_UP`, `startupBitrate`, `minBitrateKbps`, `mobileNwMaxBitrate`, `vidBweMinResetMs`, `noRtcpDecBwTime`, `noRtcpDecByStep`, `noReportDecBwMs`, `decreaseBwIntervalMs`, `increaseBwIntervalMs`, `increaseBwStepByStep`, `retryNwTimeMs`, `retryNwQueue`, `nwFailRaiseCbMs`, `maxPacketSize`, `manualControlPkt`.
- **Thang chất lượng / Codec Video / NACK / FEC**: `useBwProfile`, `bwProfiles`, `profileTier`, `useZlsBwProfile`, `videoMinBitrate`, `videoStartBitrate`, `videoMaxBitrate`, `hevcVideoMinBitrate`, `hevcVideoStartBitrate`, `hevcVideoMaxBitrate`, `minMbBr`, `maxMbBr`, `brLimitByRes`, `enableH265`, `vieHevcEncEnable`, `vieHevcDecoder`, `listHwHevcDecAllowed`, `videoHwEncoder`, `hwVideoEncoder`, `hwBitrateMode`, `h264Decoder`, `mtkHwVideoDecoder`, `mtkHwSupport`, `enableExynos`, `encPrefix`, `decPrefix`, `listPrefixNameHwEncAllowed`, `listPrefixNameHwDecAllowed`, `newLogicHWDecode`, `reInitHwDec`, `resetDecoderOnError`, `ffmpegFix`, `ffmpegDecRefact`, `h264ToolboxTsFix`, `h265ToolboxTsFix`, `profileH264`, `levelH264`, `overrideLevelH264`, `x264Preset`, `x264Tune`, `x265Preset`, `x265Tune`, `qpMin`, `qpMax`, `keyFrameIntervalMs`, `requestKeyFrameRateMs`, `temporalNum`, `spatialLayers`, `encodeThread`, `timebaseEncoding`, `alwaysCheckUpdateEnc`, `encodeMaxReset`, `encDataLimit`, `captureWidth`, `captureHeight`, `captureClosestConfigRes`, `alignRes`, `widthAlign`, `heightAlign`, `minWidth`, `maxWidth`, `minHeight`, `maxHeight`, `maxH264HwRes`, `maxH264SwRes`, `maxH265HwRes`, `maxH265SwRes`, `minH265Res`, `codecMaxFps`, `frameDropper`, `ignoreDupTsVidFrame`, `vidInitFormatInStart`, `checkFpsToRestartVideo`, `vieMaxEncodeTimeMs`, `vieMaxDecodeTimeMs`, `vieMaxSlowDurMs`, `vieSuspendTimeMs`, `vieResumeTimeMs`, `vieFixedScale`, `encodeFpsLowThreshold`, `encodeFpsNormalThreshold`, `incResTime`, `vidUpThreshold`, `incrScaleThresh`, `allowNoDown`, `tmpLimitHwSize`, `maxVideoDelayMs`, `minVideoDelayMs`, `videoCache`, `videoNack`, `ulpfec`, `optimizeRender`, `detectBadBitrate`, `resetEncoderWhenOvershoot`, `resetEncoderWhenUndershoot`, `featUndershoot`, `deltaOvershoot`, `deltaUndershoot`, `maxOvershootScoreRatio`, `maxUndershootScoreRatio`, `coeffConsecutiveBadBitrate`, `coeffDiscreteBadBitrate`, `coeffExceedMaxTargetBirate`, `vieEncBrNotWorkDur`, `vieEncBrNotWorkFx`, `vieEncBrNotWorkThresh`, `windowSize`, `lowerBoundRatio`, `upperBoundRatio`, `poorSignalPeriod`, `poorSignalTime`, `normalSignalTime`, `poorSignalNTH`, `poorSignalCheckByRtcp`, `poorSignalNoPlayout`, `badConnectionTime`, `lossPkgRateNormal`, `lossPkgRatePoor`, `calcPoorSideMode`, `dependPartnerDown`, `muteLimitVQ`, `negoVidQual`, `fastVQR`, `rangeRating`, `rangeRemoteRating`, `rangeFirstQuality`, `qualityRange`, `enableBonusRating`.
- **Audio / NetEq / APM**: `audioCodec`, `audioBitrate`, `audioSampleRate`, `audioChannel`, `audioFrameTime`, `audioNoVoiceBitrate`, `audioNoVoiceFrameSize`, `audioHDBw`, `audioHDTime`, `opusComplex`, `opusDeepPlc`, `audioFecInband`, `inbandFEC`, `useinbandfec`, `audioNack`, `audioNackLimitResendRatio`, `audioNackMaxBurstLossAllowMs`, `dynamicFptime`, `voipFTimeWifi`, `voipFTime3G`, `audioEngine`, `audioDeviceLayer`, `audioHwEngine`, `audioHwEngineFallback`, `allowAllRestartAudioAndroid`, `numberAudioDeviceReset`, `maxDurAudioDeviceReset`, `deviceDefaultSampleRate`, `overrideDefaultSampleRateHz`, `deviceReinitSampleRate`, `androidRecordingPreset`, `androidPlaybackStreamType`, `micSrc`, `micSource`, `dynamicDevice`, `offSwitchAudioDevice`, `startNoAudio`, `startAudioInRingring`, `startAudioInConnecting`, `checkFpsToRestartAudio`, `timeCheckAutoMute`, `autoModifySpeakerVolume`, `audioEchoCancellation`, `aecForMobile`, `aecOptimize`, `aecmInternalRouting`, `audioEchoRouting`, `audioEchoLevel`, `audioEchoLevelInternal`, `audioEchoComfortNoise`, `enableBuiltInAEC`, `audioNs`, `audioNoiseSuppression`, `audioNSLevel`, `audioNsLevel`, `enableBuiltInNS`, `audioGainControl`, `audioAgc`, `agcMode`, `agcLevel`, `agcMaxLevel`, `agcTargetLevel`, `agcTargetLevelInternal`, `agcGain`, `agcAdaptiveGainDb`, `agc1Enabled`, `agc1AdaptiveDigitalEnabled`, `agc2Enabled`, `agc2AdaptiveDigitalEnabled`, `agc2FixedDigitalGaindB`, `farEndAgc`, `enableBuiltInAGC`, `voiceDetect`, `audioVDLevel`, `voiceProbability`, `voiceMicMuteDetect`, `audioHighPassFilter`, `audioFastAccelarate`, `audioDelayByFT`, `maxAudioDelayMs`, `minAudioDelayMs`, `audioJitterMax`, `jitterOptimize`, `jitterPercentage`, `jitterPostponeDecode`, `audioCache`, `audioLevelHeader`, `audioEncodeWorker`, `audioEncodeWorkerMP`, `playPoorNeteq`, `neteqScoreV2`, `calcAudQuality`, `dtmfType`, `lowMicMinLvl`, `lowMicMaxLvl`, `lowMicPercent`, `lowMicTime`, `lowMicDelta`, `minVolumeLvlExpect`, `minVolumeLvlThreshold`.
- **P2P / Relay / TCP / IPv6 / Roaming / SRTP**: `enableFixP2PBeforeConfirm`, `p2pWifiMaxBr`, `p2pUseIpv6`, `p2pMapUnknowAddr`, `p2pGetOtherNATCandidateTimes`, `p2pCheckPkgRec`, `p2pReNegotiate`, `enableP2PInterfaceSelection`, `blockHostCandidate`, `blockIPCandidate`, `selectServer2Side`, `select2side`, `selectTimeoutMs`, `timeWaitSelectServer`, `timeWaitInitServer`, `maxRetryInitZRTP`, `timeSecTryNewZRTP`, `limitRelayServerConfig`, `relayLimit`, `hardLocalPort`, `use1Socket`, `asyncAddSocket`, `setSocketDF`, `removeUnusedReceiver`, `incallNego`, `renegoConfig`, `supportTCP`, `forceTCP`, `connectWithTCPServer`, `timeTryTCP`, `timeTryExtendTCP`, `timeCalleeSuggestTCP`, `echoTCP`, `echoUDP`, `echoTimesToSwitch`, `echoLossThreshold`, `echoLossIncallThreshold`, `useIPv6`, `useSocketIpv6`, `preferIpv6`, `preferIPv6`, `preferAnotherIpver`, `timeTryDiffIpversionSec`, `ipv6GAI`, `pingAlivePeriod`, `echoCallPeriod`, `periodEchoBeforeCall`, `sizeEchoBeforeCall`, `iceSwitchCellcular`, `iceSwitchP2P`, `iceSwitchTransport`, `useIceNwStatus`, `allowNonDefault3G`, `checkNwBeforeConfirm`, `autoCheckRoaming`, `roamingResetSocket`, `maxResetSocket`, `autoHangupTime`, `changeSSRC`, `resendPktInterval`, `contiousPktTime`, `checkPkgRec`, `checkPkgSent`, `srtpMode`, `srtpKey`, `srtpRTCP`, `srtpNoSeq`, `audSrtpNoSeq`.

*(Ghi chú: Ralo hiện chỉ trải phẳng tìm khóa endpoint/SRTP/P2P và copy `negoVidQual` tại `src/calls/relay.rs:44-64, 448`; toàn bộ các khóa cấu hình chất lượng, jitter, FEC, NACK, BWE phía trên đều bị Ralo bỏ qua hoặc ghi cứng khi trả answer).*

---

## Phần 5: Đối chiếu App ↔ Ralo hiện tại (Rust PC, WebUI, macOS/ZolaKit)

### 5.1. Bảng so sánh thông số tổng hợp

| Hạng mục | App Zalo Android (`libzrtc.so`) | ZolaKit (iOS/macOS) | Ralo PC Rust (`src/calls/`) | Ralo WebUI (`static/zalo/`) | Ảnh hưởng |
|---|---|---|---|---|---|
| **Opus sample rate / bitrate / frame** | 16 kHz (20 kbps) hoặc 48 kHz (32 kbps); 20 ms mặc định (đổi 20..120 ms); VBR + complexity 5 + thích nghi ANA/GCC | 48 kHz mono, 32 kbps cố định, 20 ms (`PT=113`, fallback 112) | 16 kHz mono, 20 ms (`PT=112`), không chỉnh bitrate/complexity/VBR (`udp.rs:402-403`, `relay.rs:371`) | `ScriptProcessorNode(1024)` box-filter thô xuống 16 kHz, cắt 40 ms gửi HTTP POST (`app.js:9096,9130,9162`) | Trung bình → Cao |
| **Opus In-band FEC & Audio NACK** | Có In-band FEC (bám `fraction_lost` 0..40%) + Audio NACK (tối đa 50 gói) | Không FEC, không Audio NACK | **Không FEC**, không Audio NACK (`udp.rs:1194` gọi `decode(..., false)`) | Không có (gửi PCM thô qua HTTP) | **Rất cao** |
| **Audio PLC** | Có neural PLC (`libopus 1.5.2` LPCNet/FARGAN) + NetEq `Expand`/`Merge` | Không PLC | **Không PLC**; khi trống chèn **20 ms 0x00** (`audio.rs:125`) | Không PLC; cạn thì nhảy `+60 ms`, tràn `>350 ms` thì bỏ cả chunk (`lowlat.js:20-21`) | **Rất cao** |
| **Audio Jitter Buffer** | WebRTC **NetEq** (`quantile=0.95`, target thích nghi, `Accelerate`/`PreemptiveExpand` êm) | **Không có** (chỉ lọc trùng 64 pkt, đẩy thẳng `AVAudioPlayerNode`) | `JitterBuffer(8)` cố định: **delay=0 khi đúng seq**, không timeout xả hole, tràn >8 mới nhảy (`wire.rs:529-582`) | `LowLat` queue `60..350 ms`, không bù clock drift | **Rất cao** |
| **AEC / NS / AGC** | WebRTC `AEC`/`AECM` + `NS` + `AGC1`/`AGC2` + `HPF` (hoặc HW) | Mặc định tắt AEC (`RemoteIO`); `VPIO` chỉ là flag thử nghiệm iOS, tắt trên macOS | **Không AEC thích nghi, không NS**; dùng RMS `echo::Gate` bán song công chặn thành `0` (`echo.rs:4-75`, `udp.rs:1567`); `MicAgc` đơn giản | Dùng `getUserMedia` AEC/NS/AGC của trình duyệt | **Cao** (câm chữ khi double-talk) |
| **Video Codec & HW/SW** | Ưu tiên HW `MediaCodec` H.264/H.265 → fallback `X264` / `OpenH264` trực tiếp in-process | `VideoToolbox` H.264 HW (`CVPixelBuffer` zero-copy), in-process | Gọi tiến trình con `ffmpeg` (`h264_videotoolbox` macOS, `libx264` Linux) hoặc passthrough (`video.rs:240-250`) | **RX**: `ffmpeg` giải H.264 → **nén MJPEG** → HTTP `<img>` (`video.rs:2493`). **TX**: `<canvas>` nén JPEG → HTTP POST → `ffmpeg` giải JPEG → nén H.264 | **Rất cao** (trễ & CPU WebUI) |
| **Payload Type Video RX** | H.264 `97`/`100`, H.265 `121`/`122`/`123`, RED `118`, ULPFEC `119` | H.264 `97` (delta), `98` (key) | Chỉ nhận **`{97, 98, 121}`** (`udp.rs:1269`) — từ chối PT `122`, `123`, `100`, `118`, `119` | Phụ thuộc backend Rust | **Nghiêm trọng** (`0` khung) |
| **Đóng gói RTP & MTU Video** | RFC 6184 (Single/STAP-A/FU-A) + mode 7; `MTU <= 1400 - SRTP` | Single/STAP-A/FU-A + mode 0 Annex-B; `maxPayload = 1150` | TX mode 7 (`1068 B`). RX hỗ trợ H.264 RFC6184/mode7 + HEVC, nhưng **lỗi lọc `kind = pl[0] & 31` với HEVC FU (49)** (`h264.rs:160`) | Không liên quan | **Nghiêm trọng** (nếu peer gửi HEVC) |
| **Video NACK / RTX & Reorder** | Có **Video NACK** (timer `10 ms`, max 50 pkt / 250 pkt age / `1000 ms`); TX giữ 600 pkt | Reorder `50 ms` (16 pkt), **không NACK** | Reorder `HOLD = 80 ms` (`h264.rs:8`), **RX KHÔNG gửi NACK** (`video_nack_tx=0` hardcode ở `service.rs:3276`); TX có `VideoRtxCache` 256 slot trả lời peer | Không liên quan | **Rất cao** |
| **Video PLI / Đổi chất lượng** | PLI `500 ms`; đổi bitrate / IDR tức thì trên encoder đang chạy; `BandwidthProfileManager` 9/16 bậc | PLI `500 ms`; `VTSessionSetProperty` đổi bitrate/IDR tức thì | Gửi PLI mỗi `1500 ms` (`udp.rs:1344`). Đổi bậc `Adapt` (2s) hoặc nhận PLI → **kill & spawn lại `ffmpeg`** (`video.rs:881,1156`) | Fallback snapshot `4 fps` nếu stream chậm (`app.js:10442`) | **Cao** (đứng hình 0.5–1.5s) |
| **BWE & Pacer** | GCC/TWCC (`SendSideCC`) + SCReAM + `PacedSenderImpl` (`2.5×`, ưu tiên Voice) | REMB mỗi `1s` (`180..650 kbps`), **không pacer** | **RX** có gửi TWCC `50 ms`, **TX bỏ qua TWCC của peer**; có video pacer `1 ms` theo frame (`udp.rs:1467`), chưa pacing theo BWE | Không có BWE end-to-end | **Cao** |
| **P2P / Relay / SRTP** | ZRTP Relay UDP/TCP/TLS + P2Pv2; SRTP AES-CM/AEAD | Single Relay UDP, tắt SRTP (`srtpMode=0`) | ZRTP Relay UDP + P2P **chỉ cho Audio** (`udp.rs:886,1586`); SRTP AES-CM-80 (`SrtpAutoProbe` chỉ chạy ở Audio!) | HTTPS/HTTP chunked + polling `1.5–3s` | **Cao** |

### 5.2. Danh sách từng chênh lệch cụ thể gây giật, lag, câm, 0 khung

#### Nhóm A — Đường HÌNH (lõi Rust `src/calls/`)
1. **RX từ chối Payload Type của H.265 delta (`122`/`123`), H.264 WebRTC (`100`) và Video RED/FEC (`118`/`119`)**:
   - **Ralo** (`src/calls/udp.rs:1269`): `if !matches!(plain[1]&127, 97|98|121) { self.note_video_bad(); return; }`.
   - **APK** (`0x358220..0x35823c`, `0x6a6980`): dùng PT `121` (HEVC key) kèm **`122`** (HEVC delta) / **`123`** (HEVC), hoặc `100` (H.264), `118`/`119` (RED/FEC).
   - **Hậu quả**: Mỗi gói delta/FEC đều tăng `video_bad_rx` (`self.video.bad` & `stats.video_bad`), không bao giờ ghép đủ khung hoàn chỉnh.
2. **Lỗi logic tách NAL HEVC FU/AP trong depacketizer**:
   - **Ralo** (`src/calls/h264.rs:157-178`): lấy `let kind = pl[0] & 31;` (mặt nạ 5-bit của H.264). Khi nhận gói HEVC FU (`nal_type = 49`, tức `pl[0] >> 1 == 49`, ví dụ `pl[0] = 0x62` → `0x62 & 31 = 2`), điều kiện `(1..=23).contains(&kind)` ở `h264.rs:160` đúng và đẩy thẳng gói vào `self.nal()`, nơi `h264.rs:78` kiểm tra `nal[0] >> 1 >= 48` → trả `false` → tăng `self.bad += 1` (`h264.rs:177`). Gói HEVC AP (`48`, `0x60 & 31 = 0`) cũng rớt nhánh `else { false }`.
   - **Hậu quả**: Mọi luồng HEVC phân mảnh đều bị đếm thẳng vào `video_bad_rx` và giải mã **0 khung**.
3. **Thiếu `SrtpAutoProbe` cho video và rủi ro lệch khóa/ROC khi video bật trễ**:
   - **Ralo** (`src/calls/udp.rs:1140-1184` vs `1252-1268`): Cơ chế dò hạ plain RTP (`SrtpAutoProbe`) **chỉ nằm trong `receive_audio`**, không nằm trong `receive_video`. Nếu cuộc gọi video-only, hoặc video đi plain trong khi audio chưa xác thực xong, hoặc video SRTP sai ROC/key lúc nâng cấp thoại→video, mọi gói video đều fail ở `udp.rs:1268` → `note_video_bad()`.
4. **RX hoàn toàn không gửi RTCP NACK (`video_nack_tx=0`) & giãn cách PLI quá thưa (`1500 ms`)**:
   - **Ralo** (`src/calls/h264.rs:8,97-99`, `src/calls/udp.rs:1344`, `src/calls/service.rs:3276`): Mất 1 gói video, `h264::Receiver` chỉ đợi **`HOLD = 80 ms`**, không gửi NACK (vì `service.rs:3276` hardcode `video_nack_tx=0`), lập tức bỏ qua hole, đánh dấu `need_key=true` (vứt bỏ toàn bộ P-frame tiếp theo tại `h264.rs:192`) và chờ tối đa **`1500 ms`** mới gửi 1 PLI (`udp.rs:1344`).
   - **APK** (`0x6ed0c8`, `0x6e1bf4`, `0x6e1c18`): kiểm tra mất gói mỗi **`10 ms`**, gửi RTCP NACK ngay trong cửa sổ **`1000 ms` / 250 gói**, chỉ xin PLI (chu kỳ **`500 ms`**) khi NACK thất bại.
   - **Hậu quả**: Tỷ lệ mất gói 1–2% đủ làm Ralo đứng hình **1–2 giây mỗi lần** dù băng thông còn dư.
5. **Kill & respawn tiến trình `ffmpeg` mỗi lần nhận PLI hoặc đổi bậc chất lượng**:
   - **Ralo** (`src/calls/video.rs:881-883, 1150-1171`): Khi peer gửi PLI hoặc `Adapt` đổi bậc (4 bậc thô), Ralo **kill và spawn lại `ffmpeg`**, mất hàng trăm ms đến >1 s khởi tạo lại encoder, gây giật khung đột ngột ở đầu bên kia.
   - **APK & ZolaKit** (`ZolaVoipVideoEngine.swift:1714, 2071`, `MediaCodecVideoEncoder` / `X264EncoderImpl`): ép IDR và đổi bitrate **tức thì trên cùng encoder session**, không ngắt luồng.
6. **Không nhận biết P2P cho video**:
   - **Ralo** (`src/calls/udp.rs:886-890, 1586-1589`): P2P chỉ truyền/nhận audio, video vẫn bị ghim qua relay.

#### Nhóm B — Đường TIẾNG (lõi Rust `src/calls/`)
7. **Không có Opus In-band FEC và không có PLC**:
   - **Ralo** (`src/calls/udp.rs:1194`, `src/calls/audio.rs:125`): `decoder.decode(payload, &mut decoded, false)` không đọc FEC, không gọi `decode(&[], ...)` khi mất gói; khi thiếu khung ở `output_frame`, chèn **640 bytes `0x00` (20 ms câm tuyệt đối)**.
   - **APK** (`0x57d280`, `0x755464`, `0x755558`, `libopus 1.5.2`): bật FEC động theo RTCP `fraction_lost` (`0..40%`), giải mã FEC khi mất gói đơn và dùng neural PLC (`LPCNet/FARGAN`) + NetEq `Expand`/`Merge` để nối sóng liên tục.
   - **Hậu quả**: Mất 1–2% gói gây tiếng **lẹt đẹt/rè** (gián đoạn biên độ về 0 đột ngột) hoặc **nuốt âm tiết (câm)**.
8. **`JitterBuffer(8)` cố định không có target delay & không co giãn thời gian**:
   - **Ralo** (`src/calls/wire.rs:529-582`): Khi `seq == expected`, đẩy ra ngay (**0 ms** đệm). Mạng dao động chỉ `25 ms` là `output_frame` đã gặp `Empty` (chèn 0x00), sau đó gói trễ tới lại tụt vào `broadcast(5)` gây backlog/tràn.
   - **APK** (`0x75c4e4`, `0x75adc4`): NetEq giữ target delay động theo phân vị 95% của jitter, dùng `Accelerate`/`PreemptiveExpand` nén/dãn mượt.
9. **Chống vọng bán song công (`echo::Gate`) cắt mic thành `0` khi có loa**:
   - **Ralo** (`src/calls/echo.rs:4-75`, `src/calls/udp.rs:1567-1568`): Khi far-end trong `[300, 750] ms` vượt RMS `180.0` và `mic < 2.0 * far_peak`, toàn bộ khung mic bị `samples.fill(0)`. Nói đè (double-talk) hay phòng hơi vang sẽ làm người đầu kia nghe **tiếng bị ngắt quãng/câm hẳn**.
   - **APK** (`0x57f9a8`): dùng WebRTC `AEC`/`AECM` + `NS` + `AGC1`/`AGC2` song công toàn phần.
10. **Opus khóa cứng `16 kHz / mono` (`PT=112`) & không truyền cấu hình bitrate/DTX thật**:
    - **Ralo** (`src/calls/relay.rs:371`, `src/calls/udp.rs:402`): chỉ chấp nhận `opus/16000/1` PT 112 (để bitrate/VBR/complexity mặc định auto của `libopus`, không set theo profile hay mạng), bỏ qua `opus/48000/2` PT 113 của app mới; phía TX không dùng Opus DTX mà phát gói `[0xf8, 0xff, 0xfe]` mỗi 20 ms sau `voice_hold = 250 ms` (`udp.rs:1786`).

#### Nhóm C — Thích nghi mạng & WebUI (`twcc.rs`, `video.rs`, `static/zalo/*`)
11. **Không có BWE phía TX (bỏ qua TWCC & REMB của peer)**:
    - **Ralo** (`src/calls/twcc.rs:25-88`, `src/calls/wire.rs:745-771`): gửi TWCC mỗi 50 ms lên peer nhưng **chiều ngược lại không parse RTCP TWCC (`PT=205 FMT=15`)** từ peer, cũng không có `BitrateController`/`AimdRateControl`. Chỉ dựa vào RTCP RR (chu kỳ thô) trong `Adapt` 2s.
12. **Cầu nối WebUI nén/giải JPEG 2 lần + `ffmpeg` pipe + không đồng bộ A/V + `ScriptProcessorNode`**:
    - **RX Hình** (`src/calls/video.rs:2493-2500`, `src/rest/call_video.rs:60-114`, `static/zalo/app.js:10442-10465`): Ralo chạy `ffmpeg` giải mã H.264 → nén lại **MJPEG** (`640x360`, `-q:v 7`) → đẩy HTTP multipart vào `<img>` (fallback sang polling `/snapshot` **4 fps** khi trễ >6s). Tiêu tốn CPU, băng thông lớn, giật khung và không có đồng bộ PTS với tiếng.
    - **TX Hình** (`static/zalo/app.js:9734-9799`, `src/calls/browser_cam.rs:32-76`): Trình duyệt vẽ `<canvas>` → nén JPEG → HTTP POST `15 fps` (không VSync, vượt 20 fps bị server trả `429 TooFast`) → `BrowserFeed` lặp 15 fps → `ffmpeg` giải MJPEG → nén lại H.264.
    - **Tiếng WebUI** (`static/zalo/app.js:9130, 9162`, `src/rest/call_api.rs:218-293`, `static/zalo/lowlat.js:16-31`): TX dùng `ScriptProcessorNode(1024)` trên main thread + HTTP POST từng 40 ms; RX dùng `LowLat` tạo `AudioBufferSourceNode` từ WAV chunked không resampling bù clock drift (`>350 ms` drop nguyên khối, cạn `<20 ms` nhảy `+60 ms`).

### 5.3. Truy ngược 3 hiện tượng đo thật (BAN-GIAO 05/12)

1. **Hiện tượng 1: `video_bad_rx = 496`, giải mã `0 khung`**:
   - Khớp chính xác chuỗi lỗi ở **Chênh lệch #1, #2, #3**: hoặc (a) peer gửi H.265 delta (`PT=122`/`123`), H.264 `PT=100`, hoặc Video RED/FEC (`118`/`119`) bị `udp.rs:1269` ném thẳng vào `note_video_bad()`; hoặc (b) peer gửi HEVC phân mảnh (FU type 49) bị `h264.rs:160` nhận nhầm bằng bitmask H.264 `& 31` rồi loại ở `h264.rs:78` (`self.bad += 1`); hoặc (c) `unprotect_media` video fail (`udp.rs:1268`) do thiếu `SrtpAutoProbe` cho video. Mọi gói đều tăng `video_bad_rx` (~496 gói) mà `video.frames` = 0 nên `video_decoded = 0`.
2. **Hiện tượng 2: Bản khác `4169 khung / 203 s` (~20.5 fps) nhưng giật khi mạng dao động**:
   - Khi luồng tương thích PT 97/98 và giải mã thông suốt, tốc độ trung bình đạt ~20.5 fps. Nhưng do **Chênh lệch #4** (không có RX NACK, mất 1 gói phải chờ `HOLD=80 ms` + PLI `1500 ms`), **Chênh lệch #5** (TX restart `ffmpeg` khi nhận PLI/đổi bậc), **Chênh lệch #11** (không có TX BWE/GCC bám TWCC), và **Chênh lệch #12** (WebUI MJPEG/snapshot không jitter buffer render), mỗi khi mạng dao động lập tức bị đứng hình 1–2 giây rồi giật cục.
3. **Hiện tượng 3: Tiếng đôi lúc câm/rè**:
   - Do tổng hợp **Chênh lệch #7** (không FEC + không PLC, chèn `0x00` ở `audio.rs:125` gây rè/lẹt đẹt), **Chênh lệch #8** (`JitterBuffer(8)` target 0 ms), **Chênh lệch #9** (`echo::Gate` cắt mic thành `0` khi có tiếng loa gây câm nửa câu), và **Chênh lệch #12** (`LowLat` drop khối >350 ms + `ScriptProcessorNode` miss callback ở WebUI).

---

## Phần 6: Kế hoạch sửa xếp theo tác động (P0 → P1 → P2 → P3)

### 6.1. Các hạng mục sửa theo mức độ tác động

#### P0 — Sửa các lỗi chặn hoàn toàn hình (`0 khung`, `video_bad_rx` cao) và đứt/câm tiếng tức thì

1. **Sửa phân tích Payload Type video, HEVC FU/AP & `SrtpAutoProbe` cho video**
   - **Vấn đề**: `video_bad_rx = 496`, giải mã `0 khung` khi peer dùng PT khác `97/98/121`, dùng HEVC FU/AP, hoặc video gặp SRTP mismatch/plain.
   - **Bằng chứng app**: `libzrtc.so` dùng H.264 PT `97`/`100`, H.265 PT `121`/`122`/`123`, RED/FEC `118`/`119` (`0x358220..0x35823c`, `0x4b378c`, `0x6a6980`); HEVC dùng RFC 7798 (FU type 49, AP type 48).
   - **Thay đổi đề xuất ở Ralo**:
     - `src/calls/udp.rs` (`receive_video`, `unprotect_media`): mở rộng chấp nhận PT đàm phán được (hỗ trợ cả `122`, `123`, `100`; hoặc bỏ qua/xử lý `118`/`119` thay vì gộp vào `video_bad_rx`), tách log nguyên nhân `video_bad_rx` (`srtp_fail`, `bad_pt`, `bad_nal`); mở rộng `SrtpAutoProbe` áp dụng cả khi video tới trước hoặc khi chuyển thoại → video.
     - `src/calls/h264.rs` (`Receiver::consume`): phân biệt `Codec::Hevc` trước khi lấy NAL type (`pl[0] >> 1`), triển khai tách HEVC AP (48) & FU (49) theo RFC 7798 thay vì dùng chung `pl[0] & 31` của H.264.
   - **Cách đo trước/sau (`calltrace`)**: `video_bad_rx` giảm về `0` (hoặc `< 0.1%` của `video_rx`), `video_frames_rx` > 0, `video_decoded` tăng từ `0` lên tương đương `video_frames_rx`, `decode_fps_milli >= 15000`.

2. **Bật RTCP NACK phía RX video + rút ngắn cooldown PLI về `500 ms`**
   - **Vấn đề**: Mất 1 gói video làm Ralo vứt cả frame sau `80 ms` rồi chờ PLI `1500 ms` → đứng hình 1–2s mỗi lần rớt gói nhẹ.
   - **Bằng chứng app**: `libzrtc.so` chạy `VCMJitterBuffer::SetNackSettings(50, 250, 1000)` kiểm tra mỗi `10 ms` (`0x6ed0c8`, `0x6e1bf4`), PLI timer **`500 ms`** (`0x6e1c18`).
   - **Thay đổi đề xuất ở Ralo**:
     - `src/calls/wire.rs`: thêm hàm tạo gói RTCP Generic NACK (`PT=205, FMT=1`, đối xứng với `video_nack_seqs` đã có ở `wire.rs:703`).
     - `src/calls/h264.rs` (`Receiver`): tăng cửa sổ chờ gói thiếu khi có NACK (`HOLD_NACK` ~`200–400 ms` thay vì cắt cứng `80 ms`), sinh danh sách `missing_seqs` (giới hạn `<= 50` gói, tuổi `<= 250` gói / `1000 ms`, có rate-limit gửi lại theo RTT).
     - `src/calls/udp.rs` (`video_tick`): gửi NACK định kỳ mỗi `10–20 ms` khi có gap; giảm khoảng cách PLI tối thiểu tại `udp.rs:1344` từ `1500 ms` xuống `500 ms`.
     - `src/calls/service.rs:3276`: thay `video_nack_tx=0` hardcode bằng bộ đếm `stats.video_nack_tx` thực tế (và đặt `nack_supported=yes` khi nhận được gói truyền lại).
   - **Cách đo trước/sau (`calltrace`)**: `video_nack_tx` > 0 khi có `video_seq_lost`, tỷ lệ `video_damaged_rx / video_frames_rx` và `video_pli_tx / phút` giảm mạnh, `decode_fps_milli` giữ ổn định khi giả lập mất gói 1–3%.

3. **Bật Opus PLC + Opus In-band FEC + Adaptive Jitter Buffer cho đường tiếng**
   - **Vấn đề**: Mất gói hoặc jitter nhẹ gây chèn 20 ms `0x00` (`audio.rs:125`) → tiếng rè/lẹt đẹt và câm âm tiết.
   - **Bằng chứng app**: `libzrtc.so` bật `inbandFEC` bám RTCP `fraction_lost` (`0..40%`, `0x57d9e0`), `AudioDecoderOpusImpl::DecodeRedundantInternal` (`0x755464`), `GeneratePlc` (`0x755558` → `libopus 1.5.2` neural PLC) và NetEq (`DelayManager` quantile `0.95` + `Accelerate`/`PreemptiveExpand`).
   - **Thay đổi đề xuất ở Ralo**:
     - `src/calls/udp.rs`: trên `opus::Encoder`, bật `inband_fec(true)` (`OPUS_SET_INBAND_FEC`) và cập nhật `set_packet_loss_perc` động (`0..40%`) từ `RTCP RR` của peer; bật VBR + complexity `5` (hoặc theo cấu hình); trên `opus::Decoder`, khi `JitterBuffer` phát hiện nhảy seq mất gói: (a) thử `decode(next_payload, &mut out, true)` (FEC) nếu có gói `seq+1`, (b) nếu không có FEC thì gọi `decode(&[], &mut out, false)` (**Opus PLC**) thay vì phát 0x00.
     - `src/calls/wire.rs` (`JitterBuffer`) & `src/calls/audio.rs` (`output_frame`): thêm `target_delay_ms` thích nghi (`40..120 ms` theo jitter đo được từ `RxStats`, thay vì 0 ms hiện tại), đổi `output_frame` khi tạm `Empty` sang crossfade/PLC mềm thay vì `vec![0; 640]`.
     - `src/calls/trace.rs` & `service.rs`: log thêm `audio_jitter_ms`, `audio_seq_lost`, `audio_plc_frames`, `audio_fec_frames`, `jitter_dropped_late`, `jitter_reordered`.
   - **Cách đo trước/sau (`calltrace`)**: theo dõi `audio_seq_lost`, `audio_plc_frames`, `audio_fec_frames`, `jitter_dropped_late`, và đánh giá MOS/nghe thử khi mạng jitter 30–60 ms / mất gói 3%.

#### P1 — Chống đứng hình khi thích nghi bitrate & chống câm khi nói đè (PC & lõi dùng chung)

4. **Loại bỏ việc kill/respawn `ffmpeg` khi PLI hoặc đổi bậc bitrate (chuyển sang encoder persistent/in-process)**
   - **Vấn đề**: Mỗi lần nhận PLI hoặc đổi `Adapt` level, Ralo kill và spawn lại `ffmpeg` (`video.rs:881,1156`), làm khựng hình ~0.5–1.5s.
   - **Bằng chứng app**: `libzrtc.so` (`X264EncoderImpl`, `OpenH264SvcEncoder`, `MediaCodecVideoEncoder`) và `ZolaVoipVideoEngine.swift:1714,2071` gọi API ép IDR (`x264_encoder_encode` `i_type=X264_TYPE_IDR` / `ForceKeyFrame` / `SetRates`) tức thì trên session đang chạy.
   - **Thay đổi đề xuất ở Ralo**: Dùng thư viện encoder in-process (ví dụ liên kết `openh264` / `x264` / `VideoToolbox` FFI hoặc pipe encoder không respawn khi chỉ cần IDR; với `ffmpeg` chỉ giữ làm fallback nếu chưa gắn thư viện trực tiếp) để gọi **force IDR + reconfig bitrate** không độ trễ; đồng thời nâng thang chất lượng từ 4 bậc thô (`video.rs:116-127`) lên **9–12 bậc mượt** tương tự `BandwidthProfileManager` của APK (từ `240p/150kbps` tới `720p/1500kbps`).
   - **Cách đo trước/sau (`calltrace`)**: `restarts` và `pli_restarts` ở stage `video_source` giảm về `0`; bổ sung metric `pli_to_idr_ms` và `video_encode_fps_milli` — mục tiêu `pli_to_idr_ms < 80 ms`.

5. **Triển khai TX BWE từ RTCP TWCC (`PT=205 FMT=15`) + Pacer theo BWE + Ưu tiên Audio**
   - **Vấn đề**: Ralo TX không đọc TWCC feedback của peer (`wire.rs:745-771`), thích nghi chậm theo chu kỳ 2s và chưa có pacing theo tốc độ ước lượng toàn cục.
   - **Bằng chứng app**: `libzrtc.so` dùng `SendSideCongestionController` (`0x68eb68`) + `PacedSenderImpl` (`2.5×` pacing multiplier, `VoicePacing` ưu tiên gói thoại `0x65dc9c`) + `checkSuspendSendVideo2` (tạm tắt video khi BWE quá thấp để cứu audio).
   - **Thay đổi đề xuất ở Ralo**:
     - `src/calls/wire.rs` & `twcc.rs`: parse RTCP `PT=205 FMT=15` từ peer để tính arrival delta / packet loss / trendline delay (GCC đơn giản hóa hoặc `str0m`/custom `AimdRateControl`).
     - `src/calls/udp.rs`: điều phối pacer chung audio + video với pacing factor ~`2.0–2.5×` BWE, **luôn ưu tiên audio trước video**, và cắt/hạ video về mức tối thiểu khi BWE tụt dưới ngưỡng (`< 80 kbps`).
   - **Cách đo trước/sau (`calltrace`)**: bổ sung `bwe_kbps`, `twcc_rx_fb`, `rtt_ms`, `video_tx_kbps`; kiểm tra `rtcp_loss` và `video_seq_lost` ở peer không tăng vọt khi bóp băng thông đường truyền.

6. **Thay `echo::Gate` bán song công bằng AEC thích nghi + NS thật**
   - **Vấn đề**: `echo::Gate` (`echo.rs:4-75`) điền `0` toàn bộ mic khi RMS loa lớn → câm mất chữ khi nói song song.
   - **Bằng chứng app**: `libzrtc.so` dùng WebRTC `AEC`/`AECM` + `NS` + `AGC` + `HPF` (`0x6036b4`).
   - **Thay đổi đề xuất ở Ralo**: Tích hợp WebRTC APM / `aec3` + `nnnoiseless` (hoặc `speexdsp` AEC+NS) vào đường thu PCM 16/48 kHz (`src/calls/echo.rs`, `udp.rs`), giữ `echo::Gate` làm tùy chọn fallback hoặc tắt hẳn khi dùng tai nghe / duplex AEC thật.
   - **Cách đo trước/sau (`calltrace`)**: `echo_blocked` (tỷ lệ frame bị chặn trắng) giảm từ mức cao xuống ~`0%`, vẫn không bị dội tiếng bên kia nghe.

#### P2 — Giải quyết tận gốc "xem trên WebUI không đạt yêu cầu" & Nâng cấp Audio 48 kHz / P2P Video

7. **Loại bỏ cầu nối MJPEG + WAV chunked + `ScriptProcessorNode` trên WebUI**
   - **Vấn đề**: WebUI đang giải mã H.264 rồi nén lại MJPEG (`video.rs:2493-2500`) qua HTTP `<img>` (`4–15 fps` không đồng bộ A/V), và thu mic bằng `ScriptProcessorNode` + HTTP POST 40 ms + `LowLat` không bù clock drift.
   - **Bằng chứng app**: App Android giải mã và render trực tiếp YUV/EGL/SurfaceView trên tiến trình native (không mã hóa lại MJPEG trung gian), đồng thời thu/phát audio qua tầng `AudioRecord`/`OpenSL ES` 10 ms đồng bộ theo luồng NetEq (`WebRtcAudioRecord.java:6`, `0x7615f4`).
   - **Thay đổi đề xuất**:
     - **Ngắn hạn (ít đổi kiến trúc)**: Mở **1 WebSocket nhị phân** thay thế cả HTTP POST mic 40 ms, WAV chunked và JPEG POST cam; phía Audio dùng **`AudioWorklet`** (cả capture lẫn jitter-resampling phát loa, thay `ScriptProcessorNode` và `AudioBufferSourceNode` rời rạc trong `lowlat.js`); phía Video RX dùng **WebCodecs `VideoDecoder`** (trình duyệt hiện đại) nhận thẳng H.264 Annex-B + RTP timestamp qua WS (tắt hoàn toàn `ffmpeg` nén MJPEG ở `video.rs:2493`!), tự bỏ khung lỗi/chờ keyframe và đồng bộ PTS với AudioWorklet; Video TX dùng `MediaStreamTrackProcessor` / `VideoEncoder` (WebCodecs) gửi H.264 thẳng qua WS thay cho `<canvas>.toBlob("image/jpeg")`.
     - **Dài hạn / cho PC**: Không dùng WebUI làm đường gọi chính — dùng **Native PC media path** (xem mục 6.2).
   - **Cách đo trước/sau**: Thêm trường `webui_av_drift_ms`, `webui_rx_fps`, `webui_audio_underruns` (từ JS gửi lên `/api/call/client_cam` hoặc metric WS); đo CPU tiến trình `ffmpeg` (giảm về ~0 cho RX decode trên WebCodecs) và độ trễ kính-tới-kính (glass-to-glass < 200 ms).

8. **Hỗ trợ Opus 48 kHz (`PT=113`) + Đọc `zrtc_config`/`callSetting` + P2P cho Video**
   - **Vấn đề**: Ralo khóa cứng `opus/16000/1 PT 112` (`relay.rs:371`), bỏ qua tham số `zrtc_config`/`callSetting` (bitrate, FEC, `maxAudioDelayMs`, `videoMaxBitrate`), và P2P chỉ chạy cho audio (`udp.rs:886`).
   - **Bằng chứng app**: `libzrtc.so` hỗ trợ `opus/48000/2 PT 113` (`0x57dcb8`), đọc toàn bộ `ZRtcConfig` (`0x52d778`), và chuyển cả audio+video qua P2P.
   - **Thay đổi đề xuất**: `src/calls/relay.rs` (`parse_codec_tuple`) cho phép đàm phán `opus/48000` (`PT=113`) lẫn `16000` (`PT=112`); ánh xạ một tập con an toàn các khóa từ `zrtc_config` (ví dụ `inbandFEC`, `minAudioDelayMs`, `maxAudioDelayMs`, `videoMinBitrate`, `videoMaxBitrate`, `gccPacingFactor`); mở đường `p2p` trong `udp.rs` cho packet `0x0d`/`0x0e` (video) tương tự audio.
   - **Cách đo trước/sau (`calltrace`)**: `codec_pt=113 codec_rate=48000`, `p2p_video_rx`/`p2p_video_tx` > 0 khi cùng LAN/STUN.

#### P3 — Cải thiện độ bền vận hành & Chẩn đoán (`calltrace`)

9. **Đưa đầy đủ bộ đếm ẩn trong `Stats` ra `calltrace` & đo `RTT` thực tế**:
   - **Vấn đề**: `udp.rs:215-282` đã đếm `jitter_dropped_late`, `jitter_reordered`, `mic_skipped`, `echo_blocked`, `video_rtx_tx` nhưng `service.rs` chưa ghi vào `calltrace` định kỳ; chưa có `rtt_ms`, `audio_jitter`, `audio_seq_lost`, `video_bitrate_tx/rx`.
   - **Bằng chứng app**: `libzrtc.so` liên tục thu thập RTCP stats, NetEq metrics (`neteqScoreV2`, `calcAudQuality`) và chất lượng video (`VideoQualityController`) qua `CallCallback` / `ZRtcConfig` (`logPerf`).
   - **Thay đổi đề xuất**: Bổ sung whitelist trong `src/calls/trace.rs` và phát định kỳ trong `service.rs` (mỗi 5s hoặc ở `media_summary`) các chỉ số trên + tính RTT từ `SR/RR LSR+DLSR` / `ping_reply`.
   - **Cách đo trước/sau (`calltrace`)**: Kiểm chứng mọi trường mới xuất hiện đầy đủ ở `stage=media_summary` và log định kỳ mà không bị bộ lọc `trace.rs` che thành `?`.

---

### 6.2. Phân tách kiến trúc: Lõi dùng chung vs PC vs WebUI vs macOS

| Tầng / Nền tảng | Thành phần thuộc phạm vi | Định hướng triển khai cụ thể |
|---|---|---|
| **Lõi dùng chung (Rust `src/calls/` — chạy trên PC và làm lõi FFI tiềm năng cho macOS)** | Transport & Giao thức: ZRTP Relay/P2P (`udp.rs`, `relay.rs`, `p2p.rs`), SRTP + video auto-probe (`srtp.rs`), RTP/RTCP parser/builder (PLI, **NACK**, **TWCC 2 chiều**), BWE (GCC/Aimd), Pacer ưu tiên Voice, H.264/HEVC depacketizer (`h264.rs`), Opus + In-band FEC + PLC + Adaptive Jitter Buffer (`wire.rs`, `audio.rs`), APM (`AEC3 + NS + AGC` trong `echo.rs`), `ZRtcConfig` parser, `calltrace` (`trace.rs`). | Mọi cải tiến P0–P1 ở phần lõi **chỉ cần làm 1 lần trong Rust** là đồng thời cứu cả PC native, cung cấp luồng sạch cho WebUI, và có thể đóng gói thành thư viện tĩnh C-ABI (`libralo_media.a` / `.xcframework`) nếu muốn dùng chung cho macOS. |
| **PC (Native Desktop — Linux / Windows / macOS host)** | Thu/phát âm thanh thiết bị (`cpal` / ALSA / PulseAudio / WASAPI thay cho `ffmpeg` subprocess ở `audio.rs:86`), thu camera + encoder/decoder H.264 native (in-process `openh264` / `x264` / VAAPI / NVENC) + cửa sổ render native (YUV/RGB GPU texture) **thay vì xem qua WebUI MJPEG**. | Đây là đích chủ máy nêu («cơ sở làm cho cả thoại, video PC. Chứ xem trên WebUI không đạt yêu cầu»): bỏ hẳn cầu nối HTTP/MJPEG/WAV giữa Rust và người dùng PC, giảm trễ xuống mức tương đương app native (`< 120–150 ms`). |
| **WebUI (Trình duyệt `static/zalo/*` + `src/rest/*`)** | Cầu nối WS nhị phân thay HTTP POST/MJPEG/WAV; `AudioWorklet` (capture + adaptive jitter playout); `WebCodecs` `VideoEncoder`/`VideoDecoder` nhận/gửi H.264 trực tiếp (kèm fallback MSE/MJPEG cho trình duyệt không có WebCodecs). | **Giới hạn vật lý cần ghi nhận**: dù tối ưu bằng WS + `AudioWorklet` + `WebCodecs`, trình duyệt vẫn chịu hạn chế sandbox thiết bị âm thanh (không truy cập sâu OS audio route/Bluetooth SCO/echo reference phần cứng khi gọi từ loa ngoài tách biệt), nên WebUI phù hợp điều khiển/xem phụ; gọi chính trên PC nên dùng đường Native. |
| **macOS (App macOS / `ZolaKit`)** | Có 2 lựa chọn triển khai dựa trên cùng tài liệu này: **(1) Hợp nhất lõi Rust (khuyến nghị dài hạn)**: Swift app gọi lõi Rust `src/calls/` (đã có `NACK`, `SRTP`, `TWCC`, `Pacer`, `NetEq-like`, `Opus FEC/PLC`, `P2P`) qua C-FFI, chỉ giữ phần phần cứng Apple trong Swift/C++ (`AVCaptureSession` + `VideoToolbox` zero-copy `CVPixelBuffer` + `AVAudioEngine`/VPIO `AudioUnit`). **(2) Giữ Swift `ZolaKit` độc lập**: phải bổ sung ngay vào `ZolaKit` 5 mảnh đang thiếu so với `libzrtc.so` (đã đối chiếu ở Phần 5.1): SRTP (`srtpMode=1`), Video NACK, Video Pacer + TWCC, Audio Jitter Buffer + Opus FEC/PLC, và bật AEC mặc định trên macOS (`selectForStartup`). | Dù chọn hướng (1) hay (2), phần Apple-specific luôn là `VideoToolbox` (`VTSessionSetProperty` đổi bitrate/IDR không restart), `CVPixelBuffer` Metal/IOSurface render, và `AVAudioEngine` / `CoreAudio` AEC + route recovery (`ZolaAudioRouteRecovery.swift`). |

---

## Phụ lục: Các thông số `chưa xác định` & Lộ trình Ghidra / Đo bổ sung

Các điểm dưới đây không suy diễn số liệu vì chỉ có thể đọc chính xác bằng decompile mã máy ARM64 hoặc bắt log thực tế:

| STT | Thông số `chưa xác định` | Cần làm gì để xác định (hàm / địa chỉ cụ thể trong `libzrtc.so`) |
|---|---|---|
| 1 | Giá trị mặc định khởi tạo của toàn bộ struct `ZRtcConfig` & `GroupZRtcConfig` khi JSON server không truyền (như ngưỡng mặc định `inbandFEC`, `opusDeepPlc`, `opusComplex`, `audioHwEngine`, `minAudioDelayMs`, `maxAudioDelayMs`, `aecForMobile`, `agc1Enabled`/`agc2Enabled`, `videoMinBitrate`/`Start`/`Max`, `useBwProfile`, `gccMode` mặc định) | Dịch ngược bằng Ghidra tại: `zrtc::ZRtcConfig::init()` (`0x52cf98`), `zrtc::ZRtcConfig::fromJson` (`0x52d778`), `zrtc::ZRtcConfig::_validateConfig` (`0x531db8`), `zrtc::GroupZRtcConfig::init()` (`0x567e50`), `zrtc::Peer::_initZrtcConfig()` (`0x4fc6d4`), `zrtc::Peer::_createAudioSetting` (`0x46adf0`). |
| 2 | Chu kỳ `stableTime` (`[profile, #32]`) và ngưỡng đếm ổn định (`[profile, #64]`) cho từng bậc 1..16 trong `BandwidthProfileManager` | Decompile `zrtc::BandwidthProfileManager::_init()` (`0x503b0c..0x504bbc`) và `parseFromJson()` (`0x50650c`). |
| 3 | Chu kỳ keyframe (`i_keyint_max` / `iIntraPeriod`) và cờ `b_repeat_headers` / `b_annexb` trong `X264EncoderImpl` và `OpenH264SvcEncoder` | Decompile `webrtc::X264EncoderImpl::InitEncode` (`0x6ae650..0x6ae99c`), `_applyEncoderTarget` (`0x6ae99c`), `webrtc::OpenH264SvcEncoder::_init()` (`0x6b1498`), `_initQualityConfigs()` (`0x6b1fac`). |
| 4 | Giá trị giới hạn tần suất PLI `[Peer + 928]` (`min_keyframe_req_interval`) và logic `Peer::_genKeyFrame` | Decompile `zrtc::Peer::onWebRtcJitterKeyFrameReq()` (`0x508998`), `Peer::_init()` (`0x46f510`), `Peer::_genKeyFrame(int)` (`0x470d78`). |
| 5 | `PeerJNI_zrtc_call_config_set_fec_type` (`CallConfig + 48`) còn được đọc ở nhánh phụ nào hay là dead legacy field; và `VideoRtpRtcp::enableFec` (`0x5c98bc`) có được gọi gián tiếp hay không | Tìm XREF toàn cục trong Ghidra tới offset `+48` của `CallConfig` và tới `0x5c98bc` / `Peer::_handleStartCall` (`0x4fe324`). |
| 6 | Chi tiết truyền `opusComplex`, `opusDeepPlc`, `audioChannel`, `audioSampleRate`, `audioDeviceLayer` trong `AudioDevice::setEncodeOption` | Decompile `zrtc::AudioDevice::setEncodeOption` (`0x5775c0`), `AudioDevice::_deviceInitialize` (vùng `0x576aac..0x57712c`), `Peer::_convertAudioDeviceLayerFromConfig` (`0x46ad20`). |
| 7 | Ngưỡng suy giảm/mute theo số khung mất liên tiếp trong `Expand::Process` và chu kỳ keepalive ms cụ thể trong `BasicIceController::CalculateActiveWritablePingInterval` | Decompile `webrtc::Expand::Process` (`0x769c10`), `Expand::TooManyExpands` (`0x76b50c`), `BasicIceController::CalculateActiveWritablePingInterval` (`0x572538`). |
| 8 | Bắt gói thực tế trên phiên Zalo Android/PC để xác nhận `zrtc_config` / `callSetting` thực tế máy chủ Zalo đang đẩy xuống hiện nay | Bật log `answer_payload` / `zrtc_config` sạch (không nhạy cảm) khi chạy thử ngoài đợt phân tích này. |
