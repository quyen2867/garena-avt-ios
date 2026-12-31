import ImageIO
import PhotosUI
import SwiftUI
import UniformTypeIdentifiers

struct ContentView: View {
    @State private var username = ""
    @State private var password = ""
    @State private var pickerItem: PhotosPickerItem?
    @State private var imageData: Data?
    @State private var imageLoadTask: Task<Void, Never>?
    @State private var status = "Chưa chạy."
    @State private var busy = false
    @State private var captchaHandle: UInt64?
    @State private var captchaImage: UIImage?
    @State private var captchaCode = ""

    var body: some View {
        NavigationStack {
            Form {
                Section(header: Text("Tài khoản Garena")) {
                    TextField("Tên đăng nhập", text: $username)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    SecureField("Mật khẩu", text: $password)
                }

                Section(header: Text("Ảnh avatar")) {
                    PhotosPicker(selection: $pickerItem, matching: .images) {
                        Text(imageData == nil ? "Chọn ảnh…" : "Đổi ảnh…")
                    }
                    if let imageData = imageData, let ui = UIImage(data: imageData) {
                        Image(uiImage: ui)
                            .resizable()
                            .scaledToFit()
                            .frame(maxHeight: 180)
                            .clipShape(RoundedRectangle(cornerRadius: 12))
                    }
                }

                if captchaHandle != nil {
                    Section(header: Text("Captcha")) {
                        if let captchaImage = captchaImage {
                            Image(uiImage: captchaImage)
                                .resizable()
                                .scaledToFit()
                                .frame(maxHeight: 80)
                        }
                        TextField("Nhập mã captcha", text: $captchaCode)
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                        Button("Gửi captcha") {
                            Task { await submitCaptcha() }
                        }
                        .disabled(busy || captchaCode.isEmpty)
                    }
                }

                Section {
                    Button(action: { Task { await run() } }) {
                        if busy {
                            HStack {
                                ProgressView()
                                Text("Đang chạy…")
                            }
                        } else {
                            Text("Đổi avatar")
                        }
                    }
                    .disabled(busy || username.isEmpty || password.isEmpty || imageData == nil)
                }

                Section(header: Text("Trạng thái")) {
                    Text(status)
                        .font(.footnote)
                        .textSelection(.enabled)
                }

                Section(footer: Text("Tool không chính thức, đăng nhập thẳng vào server Garena. Nên test bằng acc phụ trước. Mật khẩu chỉ dùng trong app, không lưu lại. Core v\(GarenaCore.version())")) {
                    EmptyView()
                }
            }
            .navigationTitle("Garena Avatar")
            .onChange(of: pickerItem) { item in
                imageLoadTask?.cancel()
                guard let item = item else { return }
                imageLoadTask = Task {
                    let loadedData: Data
                    do {
                        guard let data = try await item.loadTransferable(type: Data.self) else {
                            if !Task.isCancelled && pickerItem == item {
                                status = "Không đọc được ảnh đã chọn."
                            }
                            return
                        }
                        loadedData = data
                    } catch {
                        if !Task.isCancelled && pickerItem == item {
                            status = "Không tải được ảnh (kiểm tra kết nối nếu ảnh nằm trên iCloud): \(error.localizedDescription)"
                        }
                        return
                    }
                    let normalized = await Task.detached(priority: .userInitiated) {
                        Self.normalizeImage(loadedData)
                    }.value
                    guard !Task.isCancelled && pickerItem == item else { return }
                    imageData = normalized
                }
            }
        }
    }

    /// Keeps supported formats (JPEG/PNG/WebP/GIF/BMP) under Rust's 24MP / 32MB
    /// limits untouched so PNG alpha and original quality are preserved.
    /// Converts HEIC/HEIF or oversized photos off the main actor using ImageIO.
    private static func normalizeImage(_ data: Data) -> Data {
        let maxBytes = 32 * 1024 * 1024
        let maxPixels: Int64 = 24_000_000
        guard let source = CGImageSourceCreateWithData(data as CFData, nil) else {
            return data
        }
        let supported: Set<String> = [
            UTType.jpeg.identifier,
            UTType.png.identifier,
            UTType.webP.identifier,
            UTType.gif.identifier,
            UTType.bmp.identifier,
        ]
        if let typeID = CGImageSourceGetType(source).map({ $0 as String }),
           supported.contains(typeID),
           data.count <= maxBytes,
           let props = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
           let width = (props[kCGImagePropertyPixelWidth] as? NSNumber)?.int64Value,
           let height = (props[kCGImagePropertyPixelHeight] as? NSNumber)?.int64Value,
           width > 0, height > 0, width <= maxPixels / height {
            return data
        }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: 2048,
        ]
        guard let cgImage = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else {
            return data
        }
        let ui = UIImage(cgImage: cgImage)
        let hasAlpha: Bool
        switch cgImage.alphaInfo {
        case .first, .last, .premultipliedFirst, .premultipliedLast:
            hasAlpha = true
        default:
            hasAlpha = false
        }
        if hasAlpha, let png = ui.pngData() {
            return png
        }
        return ui.jpegData(compressionQuality: 0.92) ?? data
    }

    private func run() async {
        guard let raw = imageData else { return }
        busy = true
        defer { busy = false }
        if let handle = captchaHandle {
            GarenaCore.cancel(handle: handle)
            captchaHandle = nil
            captchaImage = nil
            captchaCode = ""
        }
        status = "Đang xử lý ảnh…"
        let prepared: Data
        switch await GarenaCore.prepareImage(raw) {
        case .success(let data):
            prepared = data
        case .failure(let failure):
            status = "Ảnh lỗi: \(describe(failure.code))" + detailSuffix(failure.detail)
            return
        }
        status = "Đang đăng nhập + tải ảnh lên…"
        // Android sends Build.MODEL; send device model equivalent.
        let model = UIDevice.current.model
        let result = await GarenaCore.changeAvatar(
            account: username, password: password,
            preparedImage: prepared, model: model)
        processResult(result)
    }

    private func submitCaptcha() async {
        guard let handle = captchaHandle else { return }
        busy = true
        defer { busy = false }
        status = "Đang gửi captcha…"
        let result = await GarenaCore.continueCaptcha(handle: handle, answer: captchaCode)
        captchaCode = ""
        processResult(result)
    }

    private func processResult(_ result: GarenaCore.Response) {
        if result.ok {
            captchaHandle = nil
            captchaImage = nil
            password = ""
            status = "Xong! Avatar đã được đổi."
        } else if result.code == "captcha_required", let handle = result.handle {
            captchaHandle = handle
            if let data = result.captchaImage {
                captchaImage = UIImage(data: data)
            }
            status = "Garena đòi captcha. Nhập mã rồi bấm Gửi captcha."
        } else {
            captchaHandle = nil
            captchaImage = nil
            captchaCode = ""
            status = "Lỗi: \(describe(result.code))" + detailSuffix(result.detail)
        }
    }

    private func detailSuffix(_ detail: String?) -> String {
        guard let detail = detail, !detail.isEmpty else { return "" }
        return "\nChi tiết: \(detail)"
    }

    private func describe(_ code: String) -> String {
        let messages: [String: String] = [
            "invalid_image": "Ảnh không hợp lệ.",
            "unsupported_format": "Định dạng ảnh không hỗ trợ (dùng PNG/JPEG/WebP/GIF/BMP).",
            "image_too_large": "Ảnh quá lớn.",
            "invalid_state": "Trạng thái không hợp lệ, chạy lại từ đầu.",
            "server_error": "Server Garena báo lỗi.",
            "integrity_error": "Dữ liệu trả về không hợp lệ.",
            "invalid_argument": "Thiếu thông tin đăng nhập/ảnh.",
            "captcha_required": "Cần captcha.",
            "captcha_fetch_failed": "Không tải được ảnh captcha.",
            "login_rejected": "Sai tên đăng nhập hoặc mật khẩu.",
            "http_error": "Không tải được ảnh lên server Garena.",
            "network_error": "Không kết nối được server Garena.",
            "not_logged_in": "Chưa đăng nhập.",
            "internal_error": "Lỗi nội bộ.",
        ]
        return messages[code] ?? code
    }
}
