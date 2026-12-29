import Foundation

/// Swift wrapper around the Rust core C FFI (garena_core.h).
/// All calls block on network I/O, so they run on a background queue.
enum GarenaCore {
    struct Response {
        var ok: Bool
        var code: String
        var handle: UInt64?
        var captchaImage: Data?
    }

    static func version() -> String {
        guard let ptr = garena_version() else { return "?" }
        defer { garena_free_string(ptr) }
        return String(cString: ptr)
    }

    struct Failure: Error { var code: String }

    /// Decode/EXIF-rotate/center-crop to 512x512 in Rust.
    static func prepareImage(_ data: Data) async -> Result<Data, Failure> {
        await Task.detached(priority: .userInitiated) {
            var out: UnsafeMutablePointer<UInt8>?
            var outLen = 0
            var outError: UnsafeMutablePointer<CChar>?
            let code = data.withUnsafeBytes { raw -> Int32 in
                garena_prepare_image(
                    raw.bindMemory(to: UInt8.self).baseAddress, data.count,
                    &out, &outLen, &outError)
            }
            if code == 0, let out = out {
                let prepared = Data(bytes: out, count: outLen)
                garena_free_buffer(out, outLen)
                return .success(prepared)
            }
            if let outError = outError {
                let json = String(cString: outError)
                garena_free_string(outError)
                return .failure(Failure(code: parse(json)?.code ?? "invalid_image"))
            }
            return .failure(Failure(code: "invalid_image"))
        }.value
    }

    static func changeAvatar(account: String, password: String,
                             preparedImage: Data, model: String) async -> Response {
        await Task.detached(priority: .userInitiated) {
            let jsonPtr = preparedImage.withUnsafeBytes { raw in
                garena_change_avatar(
                    account, password,
                    raw.bindMemory(to: UInt8.self).baseAddress,
                    preparedImage.count, model)
            }
            return consume(jsonPtr)
        }.value
    }

    static func continueCaptcha(handle: UInt64, answer: String) async -> Response {
        await Task.detached(priority: .userInitiated) {
            consume(garena_continue_captcha(handle, answer))
        }.value
    }

    static func cancel(handle: UInt64) {
        garena_cancel(handle)
    }

    private static func consume(_ ptr: UnsafeMutablePointer<CChar>?) -> Response {
        guard let ptr = ptr else {
            return Response(ok: false, code: "internal_error", handle: nil, captchaImage: nil)
        }
        defer { garena_free_string(ptr) }
        let json = String(cString: ptr)
        return parse(json) ?? Response(ok: false, code: "internal_error",
                                        handle: nil, captchaImage: nil)
    }

    private static func parse(_ json: String) -> Response? {
        guard let data = json.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        else { return nil }
        var captcha: Data?
        if let b64 = obj["captcha_image"] as? String {
            captcha = Data(base64Encoded: b64)
        }
        return Response(
            ok: obj["ok"] as? Bool ?? false,
            code: obj["code"] as? String ?? "unknown",
            handle: (obj["handle"] as? NSNumber)?.uint64Value,
            captchaImage: captcha)
    }
}
