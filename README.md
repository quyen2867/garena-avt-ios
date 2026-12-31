# Garena Avatar Changer — iOS
(MIT — xem `LICENSE` và `NOTICE`; file nhị phân `rust/vendor/sign_cos.wasm`
không thuộc MIT, quyền thuộc tác giả gốc).

Tool không chính thức, đăng nhập thẳng vào server Garena bằng giao thức của
client gốc. Nên test bằng acc phụ trước. Mật khẩu chỉ dùng trong app,
không lưu lại, không gửi đi đâu ngoài server Garena.

## Trạng thái (v1.0.0)

- IPA chưa ký đã build thành công bằng GitHub Actions và đã test đổi avatar
  thành công trên iPhone ngày 29/12/2026. Tải ở mục **Releases**:
  `GarenaAvt-unsigned.ipa`.
- Core Rust + FFI qua `cargo test --release` trên host (20 unit test +
  doc-test), `cargo fmt --check` và `cargo clippy -D warnings` sạch; CI chạy
  lại các bước này ở mỗi lần build.
- Kiến trúc, giới hạn đã biết: xem các mục dưới.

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

Workflow chạy trên `macos-15`, ghim Rust `1.98.1`: cài target
`aarch64-apple-ios`, chạy `cargo fmt --check`, `cargo clippy --release
--all-targets -- -D warnings` và `cargo test --release` trên host, sau đó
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

## Giới hạn đã biết

- CI chỉ build cho thiết bị thật (`aarch64-apple-ios`); simulator cần build
  local với target `aarch64-apple-ios-sim` (Xcode Run mặc định chọn target này).
- IPA phát hành là bản chưa ký; với Apple ID free app hết hạn sau **7 ngày**.
- Luồng captcha chỉ chạy khi Garena yêu cầu; bản v1.0.0 mới được xác nhận
  đổi avatar thành công trên iPhone (chưa có báo cáo cho simulator/iPad).
