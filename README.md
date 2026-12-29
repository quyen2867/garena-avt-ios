# Garena Avatar Changer — iOS

App iOS đổi avatar Garena, port từ bản Android
[Yakayna/Garena-Avatar-Changer](https://github.com/Yakayna/Garena-Avatar-Changer)
(MIT — xem `LICENSE` và `NOTICE`; file nhị phân `rust/vendor/sign_cos.wasm`
không thuộc MIT, quyền thuộc tác giả gốc).

Tool không chính thức, đăng nhập thẳng vào server Garena bằng giao thức của
client gốc. Nên test bằng acc phụ trước. Mật khẩu chỉ dùng trong app,
không lưu lại, không gửi đi đâu ngoài server Garena.

## Kiến trúc

- `rust/` — core Rust gốc (login TCP, Wasmi chạy `sign_cos.wasm`, xử lý ảnh
  512×512, upload HTTP, captcha pause/resume), bỏ JNI bridge của Android,
  thêm `src/ffi.rs`: C FFI trả JSON giống hệt API Android
  (`garena_change_avatar`, `garena_continue_captcha`, `garena_cancel`,
  `garena_prepare_image`, `garena_version`).
- `GarenaAvt/` — SwiftUI UI mỏng: nhập user/pass, chọn ảnh (PhotosPicker),
  nhập captcha khi bị đòi. `GarenaCore.swift` bọc C FFI qua bridging header.
- Core tự làm hết mạng (TCP + HTTP thuần bằng std), không cần ATS exception.

## Build IPA bằng GitHub Actions (khuyên dùng)

1. Tạo repo GitHub mới, push toàn bộ thư mục này lên nhánh `main`.
2. Vào tab **Actions** → **Build unsigned IPA** → **Run workflow**
   (push lên `main` cũng tự chạy).
3. Tải artifact `GarenaAvt-unsigned-ipa`, giải nén lấy `GarenaAvt-unsigned.ipa`.

Workflow chạy trên `macos-14`: cài Rust + target `aarch64-apple-ios`,
`cargo build --release` ra staticlib, rồi `xcodebuild` với
`CODE_SIGNING_ALLOWED=NO` và đóng gói `Payload/` thành IPA chưa ký.

## Cài lên iPhone (sideload)

IPA chưa ký, cài bằng SideStore/AltStore với Apple ID của m:

1. Mở SideStore/AltStore → **+** → chọn `GarenaAvt-unsigned.ipa`.
2. Apple ID free: app hết hạn sau **7 ngày**, phải refresh/re-sign;
   tối đa 3 app sideload cùng lúc.
3. Lần đầu mở: **Cài đặt → Cài đặt chung → VPN & Quản lý thiết bị** →
   tin cậy nhà phát triển nếu iOS hỏi.

## Build local trên Mac

Cần Xcode + Rust (`rustup target add aarch64-apple-ios`, thêm
`aarch64-apple-ios-sim` nếu chạy simulator). Mở `GarenaAvt.xcodeproj`,
bấm Run — build phase "Build Rust core" tự chạy cargo. Muốn chạy máy thật
thì chọn team ký của m trong Signing & Capabilities (project mặc định tắt
ký để build IPA chưa ký).

## Kiểm tra core không cần iPhone

```sh
cd rust && cargo test --release
```

## Chưa kiểm chứng

Project này được dựng trên Linux, không có Xcode: chưa biên dịch Swift,
chưa chạy thử trên iPhone, chưa test đăng nhập thật. Phần core Rust +
FFI đã qua `cargo test` trên host (xem lịch sử commit/CI). Nếu build
Actions lỗi, gửi log lỗi để sửa tiếp.
