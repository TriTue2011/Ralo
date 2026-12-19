/* Dịch tại nơi hiển thị; giữ mã gốc để xử lý trạng thái/API. */
(function (root) {
  "use strict";
  const messages = Object.freeze({
    chua_dang_nhap: "Phiên Web/PC của tài khoản này đã đăng xuất. Đăng nhập lại để xem thông báo, tin nhắn, cuộc gọi.",
    chua_dang_nhap_app: "Bạn cần đăng nhập ứng dụng Ralo để tiếp tục.",
    chua_dang_nhap_mobile: "Chưa đăng nhập Điện thoại. Đăng nhập để xem Tường nhà.",
    chi_che_do_dien_thoai: "Tường nhà chỉ có ở chế độ Điện thoại",
    chua_ho_tro_dien_thoai: "Chưa hỗ trợ ở chế độ Điện thoại",
    khong_ap_dung_dien_thoai: "Không áp dụng ở chế độ Điện thoại",
    thuoc_dong_bo_pc_dt: "Thuộc luồng đồng bộ PC↔Điện thoại",
    kho_goi_dien_thoai_chua_san_sang: "Dịch vụ cuộc gọi Điện thoại chưa sẵn sàng",
    rejected: "Yêu cầu đã bị từ chối.",
    privacy_locked: "Ứng dụng đang khóa. Mở khóa để tiếp tục.",
    session_rejected: "Phiên PC/Web bị máy chủ từ chối. Hãy đăng nhập lại.",
    remote_revoked: "Phiên PC/Web đã bị thu hồi hoặc đăng nhập ở nơi khác. Hãy đăng nhập lại.",
    network: "Mất kết nối mạng. Vui lòng thử lại.",
    upstream_timeout: "Hết thời gian chờ máy chủ. Vui lòng thử lại.",
    timeout: "Hết thời gian chờ. Vui lòng thử lại.",
    server_rejected: "Máy chủ từ chối yêu cầu. Vui lòng thử lại sau.",
    rate_limited: "Thao tác quá nhanh. Vui lòng chờ rồi thử lại.",
    khong_tim_thay: "Không tìm thấy dữ liệu được yêu cầu.",
    loi_khong_xac_dinh: "Chưa thực hiện được thao tác. Vui lòng thử lại.",
    loi_luu: "Không lưu được thay đổi. Vui lòng thử lại.",
    device_profile_khong_hop_le: "Hồ sơ thiết bị không hợp lệ (chỉ hỗ trợ Điện thoại hoặc iPad).",
    tai_khoan_khong_ho_tro_catalog: "Danh mục sản phẩm chỉ khả dụng cho tài khoản Business đã bật tính năng danh mục.",
    khong_tai_duoc_nhat_ky: "Không tải được thay đổi hồ sơ từ máy chủ. Vui lòng thử lại.",
    chua_anh_xa_id_dien_thoai: "Hội thoại PC cũ này chưa được ghép với nhóm hoặc người dùng ở chế độ Điện thoại.",
    doi_hinh_nen_hai_ben_chi_ho_tro_dien_thoai: "Đổi hình nền cho cả hai bên / cả nhóm chỉ hỗ trợ ở chế độ Điện thoại.",
    hinh_nen_can_anh_de_dong_bo: "Cần ảnh hợp lệ để đồng bộ hình nền lên máy chủ.",
    khong_doc_duoc_anh_nen: "Không đọc được tệp ảnh nền trên máy chủ.",
    khong_tai_duoc_anh_len_zalo: "Không tải được ảnh nền lên máy chủ. Vui lòng thử lại.",
    khong_gui_duoc_chu_de: "Không gửi được lệnh đổi hình nền sang máy chủ. Vui lòng thử lại.",
    chi_truong_pho_nhom_moi_duoc_doi_hinh_nen: "Chỉ trưởng/phó nhóm mới được đổi hình nền cho cả nhóm.",
    chua_ket_noi_socket_dien_thoai: "Chưa kết nối tới máy chủ phiên Điện thoại. Vui lòng thử lại.",
    anh_nen_chua_duoc_tai_len: "Ảnh nền chưa được tải lên máy chủ.",
    anh_goi_chua_duoc_nhap: "Ảnh trong gói chưa được nhập trên máy chủ.",
    anh_tele_chua_duoc_xuat: "Ảnh Telegram chưa sẵn sàng trên máy chủ.",
    tai_khoan_da_doi: "Tài khoản đã thay đổi. Hãy mở lại bộ chọn hình nền.",
    ma_chu_de_khong_hop_le: "Mã chủ đề không hợp lệ.",
    url_chu_de_khong_hop_le: "Địa chỉ ảnh chủ đề không thuộc máy chủ cho phép.",
    khong_tai_duoc_chu_de_zalo: "Không tải được bộ hình nền có sẵn từ máy chủ.",
    mau_thanh_tieu_de_khong_hop_le: "Màu thanh tiêu đề của chủ đề không hợp lệ.",
    khong_tai_duoc_hinh_nen_zalo: "Không tải được bộ hình nền có sẵn từ máy chủ.",
    dia_chi_anh_chu_de_khong_duoc_phep: "Địa chỉ ảnh hình nền không thuộc máy chủ cho phép.",
    chinh_sach_tin_het_han_khong_hop_le: "Tuỳ chọn xử lý tin hết hạn không hợp lệ.",
    khong_luu_duoc_chinh_sach_tin_het_han: "Không lưu được cài đặt xử lý tin hết hạn trên máy chủ.",
    da_gui_nhung_chua_dat_duoc_lich: "Đã gửi tin, nhưng chưa đặt được lịch tự xoá Ralo.",
    giu_ban_luu_khong_hop_le: "Giá trị giữ bản lưu khi tự xoá phải là bật hoặc tắt.",
    thieu_so_dien_thoai: "Hãy nhập số điện thoại.",
    so_dien_thoai_khong_hop_le: "Hãy nhập số điện thoại.",
    qua_han_tai_cloud: "Hết thời gian chờ tải lịch sử Cloud từ máy chủ. Vui lòng thử lại.",
    loi_may_chu_cloud: "Máy chủ Cloud báo lỗi khi tải lịch sử tin nhắn. Vui lòng thử lại.",
    loi_giai_ma_cloud: "Không giải mã được dữ liệu lịch sử Cloud từ máy chủ.",
    loi_tai_lich_su_cloud: "Không tải được lịch sử Cloud từ máy chủ. Vui lòng thử lại.",
    phien_dien_thoai_chua_san_sang: "Phiên Điện thoại chưa sẵn sàng. Vui lòng đăng nhập lại.",
    chi_ho_tro_phien_dien_thoai: "Tính năng này chỉ hỗ trợ ở phiên Điện thoại.",
    qr_khong_duoc_rong: "Nội dung mã QR không được để trống.",
    qr_phai_la_chuoi: "Dữ liệu mã QR không hợp lệ.",
    qr_qua_dai: "Nội dung mã QR vượt quá độ dài cho phép.",
    qr_khong_dung_dinh_dang: "Mã QR không đúng định dạng đăng nhập.",
    qr_token_khong_duoc_rong: "Thiếu mã xác nhận phiên QR.",
    qr_token_phai_la_chuoi: "Mã xác nhận phiên QR không hợp lệ.",
    qr_token_qua_dai: "Mã xác nhận phiên QR vượt quá độ dài cho phép.",
    qr_token_khong_hop_le: "Mã xác nhận phiên QR không hợp lệ hoặc đã hết hạn.",
    dong_y_phai_la_bool: "Giá trị xác nhận đăng nhập không hợp lệ.",
    chua_ho_tro_giai_ma_qr_dang_nhap: "Máy chủ hiện chưa hỗ trợ giải mã QR đăng nhập máy tính.",
    chua_ho_tro_xac_nhan_qr_dang_nhap: "Máy chủ hiện chưa hỗ trợ xác nhận QR đăng nhập máy tính.",
    chua_ho_tro_tra_cuu_thiet_bi_qr_dang_nhap: "Đã nhận mã QR đăng nhập (/qr/l?tk=), nhưng máy chủ chưa có lệnh tra cứu thông tin thiết bị đăng nhập.",
    privacy_ids_trong: "Vui lòng chọn ít nhất 1 bạn bè cho quyền xem này.",
    privacy_ids_qua_100: "Chỉ được chọn tối đa 100 bạn bè.",
    privacy_ids_khong_hop_le: "Danh sách bạn bè quyền xem không hợp lệ.",
    privacy_ids_khong_ap_dung: "Quyền xem này không dùng danh sách bạn bè riêng.",
    toa_do_khong_hop_le: "Toạ độ vị trí không hợp lệ.",
    tham_so_dia_diem_khong_hop_le: "Tham số tìm địa điểm không hợp lệ.",
  });
  const BARE_CODE_RE = /^[a-z][a-z0-9]*(?:_[a-z0-9]+)+$/;
  const HAS_VI_ACCENT_RE = /[\u00C0-\u024F\u1E00-\u1EFF]/;
  function text(value) {
    const raw = String(value == null ? "" : value);
    const trimmed = raw.trim();
    if (!trimmed) return raw;
    if (Object.prototype.hasOwnProperty.call(messages, trimmed)) return messages[trimmed];
    if (BARE_CODE_RE.test(trimmed)) return "Chưa thực hiện được thao tác. Vui lòng thử lại.";
    const m = raw.match(/^([^:()=]+:\s*)([a-z][a-z0-9]*(?:_[a-z0-9]+)+)\s*$/);
    if (m) {
      const prefix = m[1];
      const code = m[2];
      if (Object.prototype.hasOwnProperty.call(messages, code)) return prefix + messages[code];
      if (!HAS_VI_ACCENT_RE.test(prefix) || /lỗi|không .*được|thất bại|chưa .*được/i.test(prefix)) {
        return prefix + "Chưa thực hiện được thao tác. Vui lòng thử lại.";
      }
    }
    return raw;
  }
  root.RaloErrors = Object.freeze({ messages, text });
})(window);
