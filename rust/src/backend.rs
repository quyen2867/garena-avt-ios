//! Safe Rust bridge to the `sign_cos.wasm` protocol/signing module.
//!
//! The WebAssembly module only gets two host imports: an OS random source and
//! a clock. It has no filesystem, network or process access. All calls into it
//! go through Wasmi's checked interpreter.

use crate::error::{AvatarError, CoreResult};
use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};
use wasmi::{
    Caller, Engine, Error, Instance, Linker, Memory, Module, Store, StoreLimits,
    StoreLimitsBuilder, TypedFunc, WasmParams, WasmResults,
};

const SIGN_COS_WASM: &[u8] = include_bytes!("../vendor/sign_cos.wasm");
const MAX_WASM_MEMORY_BYTES: usize = 8 * 1024 * 1024;

struct HostState {
    memory: Option<Memory>,
    limits: StoreLimits,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadChunk {
    pub path: String,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadTarget {
    pub host: String,
    pub path: String,
    pub timeout_ms: u64,
}

/// Stateful wrapper around the protocol/signing WebAssembly module.
pub struct Backend {
    store: Store<HostState>,
    instance: Instance,
    memory: Memory,
}

impl fmt::Debug for Backend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Backend").finish_non_exhaustive()
    }
}

impl Backend {
    pub fn new() -> CoreResult<Self> {
        let config = wasmi::Config::default();
        let engine = Engine::new(&config);
        let module =
            Module::new(&engine, SIGN_COS_WASM).map_err(|err| wasm_error("compile", err))?;
        let mut store = Store::new(
            &engine,
            HostState {
                memory: None,
                limits: StoreLimitsBuilder::new()
                    .memory_size(MAX_WASM_MEMORY_BYTES)
                    .build(),
            },
        );
        store.limiter(|state| &mut state.limits);

        let mut linker = Linker::<HostState>::new(&engine);
        linker
            .func_wrap(
                "env",
                "host_fill_random",
                |mut caller: Caller<'_, HostState>, ptr: i32, len: i32| -> Result<(), Error> {
                    let memory = caller
                        .data()
                        .memory
                        .ok_or_else(|| Error::new("memory is not ready"))?;
                    let data = memory.data_mut(&mut caller);
                    let range = checked_range(ptr, len, data.len())
                        .ok_or_else(|| Error::new("random buffer is out of bounds"))?;
                    getrandom::getrandom(&mut data[range])
                        .map_err(|err| Error::new(format!("random source failed: {err}")))?;
                    Ok(())
                },
            )
            .map_err(|err| wasm_error("link host_fill_random", err))?;
        linker
            .func_wrap(
                "env",
                "host_import",
                |mut caller: Caller<'_, HostState>,
                 index: i32,
                 ptr: i32,
                 _len: i32|
                 -> Result<i32, Error> {
                    if index != 2 {
                        return Ok(0);
                    }
                    let memory = caller
                        .data()
                        .memory
                        .ok_or_else(|| Error::new("memory is not ready"))?;
                    let data = memory.data_mut(&mut caller);
                    let start = usize::try_from(ptr)
                        .map_err(|_| Error::new("clock pointer is negative"))?;
                    let end = start
                        .checked_add(4)
                        .ok_or_else(|| Error::new("clock pointer overflow"))?;
                    let slot = data
                        .get_mut(start..end)
                        .ok_or_else(|| Error::new("clock buffer is out of bounds"))?;
                    let seconds = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs();
                    let low = (seconds & 0xffff_ffff) as u32;
                    slot.copy_from_slice(&low.to_le_bytes());
                    Ok(4)
                },
            )
            .map_err(|err| wasm_error("link host_import", err))?;

        let instance = linker
            .instantiate_and_start(&mut store, &module)
            .map_err(|err| wasm_error("instantiate", err))?;
        let memory = instance
            .get_memory(&store, "memory")
            .ok_or_else(|| AvatarError::Internal("signing module has no memory export".into()))?;
        store.data_mut().memory = Some(memory);

        Ok(Self {
            store,
            instance,
            memory,
        })
    }

    fn get_func<Params: WasmParams, Results: WasmResults>(
        &self,
        name: &str,
    ) -> CoreResult<TypedFunc<Params, Results>> {
        self.instance
            .get_typed_func::<Params, Results>(&self.store, name)
            .map_err(|err| wasm_error(&format!("export {name}"), err))
    }

    fn call_i32(&mut self, name: &str) -> CoreResult<i32> {
        let func = self.get_func::<(), i32>(name)?;
        func.call(&mut self.store, ())
            .map_err(|err| wasm_error(name, err))
    }

    fn call_void(&mut self, name: &str) -> CoreResult<()> {
        let func = self.get_func::<(), ()>(name)?;
        func.call(&mut self.store, ())
            .map_err(|err| wasm_error(name, err))
    }

    fn call_i32_to_i32(&mut self, name: &str, arg: i32) -> CoreResult<i32> {
        let func = self.get_func::<i32, i32>(name)?;
        func.call(&mut self.store, arg)
            .map_err(|err| wasm_error(name, err))
    }

    fn call_i32_to_void(&mut self, name: &str, arg: i32) -> CoreResult<()> {
        let func = self.get_func::<i32, ()>(name)?;
        func.call(&mut self.store, arg)
            .map_err(|err| wasm_error(name, err))
    }

    fn memory_bytes(&self, ptr: i32, len: i32) -> CoreResult<Vec<u8>> {
        let data = self.memory.data(&self.store);
        let range = checked_range(ptr, len, data.len()).ok_or_else(|| {
            AvatarError::Internal("signing module returned an out-of-bounds pointer".into())
        })?;
        Ok(data[range].to_vec())
    }

    fn write_memory(&mut self, ptr: i32, bytes: &[u8]) -> CoreResult<()> {
        let data = self.memory.data_mut(&mut self.store);
        let start = usize::try_from(ptr).map_err(|_| {
            AvatarError::Internal("signing module returned a negative pointer".into())
        })?;
        let end = start
            .checked_add(bytes.len())
            .ok_or_else(|| AvatarError::Internal("signing buffer pointer overflow".into()))?;
        let slot = data.get_mut(start..end).ok_or_else(|| {
            AvatarError::Internal("signing module returned an out-of-bounds buffer".into())
        })?;
        slot.copy_from_slice(bytes);
        Ok(())
    }

    fn read_buffer(&mut self, ptr_export: &str, size_export: &str) -> CoreResult<Vec<u8>> {
        let size = self.call_i32(size_export)?;
        let ptr = self.call_i32(ptr_export)?;
        self.memory_bytes(ptr, size)
    }

    fn read_string(&mut self, ptr_export: &str, size_export: &str) -> CoreResult<String> {
        let bytes = self.read_buffer(ptr_export, size_export)?;
        String::from_utf8(bytes)
            .map_err(|err| AvatarError::Internal(format!("backend string was not UTF-8: {err}")))
    }

    /// Some getters compute and store their buffer on the pointer call, so
    /// they must be read pointer-first, exactly like the JS bridge does for
    /// `uploadContentType()`.
    fn read_string_pointer_first(
        &mut self,
        ptr_export: &str,
        size_export: &str,
    ) -> CoreResult<String> {
        let ptr = self.call_i32(ptr_export)?;
        let size = self.call_i32(size_export)?;
        let bytes = self.memory_bytes(ptr, size)?;
        String::from_utf8(bytes)
            .map_err(|err| AvatarError::Internal(format!("backend string was not UTF-8: {err}")))
    }

    fn read_output(&mut self) -> CoreResult<Vec<u8>> {
        self.read_buffer("output_ptr", "output_size")
    }

    fn read_info(&mut self) -> CoreResult<Vec<u8>> {
        self.read_buffer("info_ptr", "info_size")
    }

    fn write_input(&mut self, bytes: &[u8]) -> CoreResult<()> {
        let len = i32::try_from(bytes.len()).map_err(|_| AvatarError::InvalidArgument)?;
        let ptr = self.call_i32_to_i32("input_reserve", len)?;
        self.write_memory(ptr, bytes)?;
        self.call_i32_to_void("input_commit", len)
    }

    fn write_scratch(&mut self, bytes: &[u8]) -> CoreResult<()> {
        let len = i32::try_from(bytes.len()).map_err(|_| AvatarError::InvalidArgument)?;
        let ptr = self.call_i32_to_i32("scratch_reserve", len)?;
        self.write_memory(ptr, bytes)?;
        self.call_i32_to_void("scratch_commit", len)
    }

    pub fn reset(&mut self) -> CoreResult<()> {
        self.call_void("reset")
    }

    pub fn version(&mut self) -> CoreResult<String> {
        let raw = self.call_i32("version")? as u32;
        Ok(format!("{}.{}", raw >> 16, raw & 0xffff))
    }

    pub fn stage(&mut self) -> CoreResult<i32> {
        self.call_i32("current_stage")
    }

    pub fn gxx_host(&mut self) -> CoreResult<(String, u16)> {
        let host = self.read_string("gxx_host_ptr", "gxx_host_size")?;
        let port = self.call_i32("gxx_port")?;
        let port = u16::try_from(port)
            .map_err(|_| AvatarError::Internal("backend returned an invalid GXX port".into()))?;
        Ok((host, port))
    }

    pub fn upload_target(&mut self) -> CoreResult<UploadTarget> {
        let host = self.read_string("upload_host_ptr", "upload_host_size")?;
        let path = self.read_string("upload_path_ptr", "upload_path_size")?;
        let timeout_ms = self.call_i32("upload_timeout_ms")?.max(0) as u64;
        Ok(UploadTarget {
            host,
            path,
            timeout_ms,
        })
    }

    pub fn upload_content_type(&mut self) -> CoreResult<String> {
        self.read_string_pointer_first("upload_content_type_ptr", "upload_content_type_size")
    }

    pub fn start_login(&mut self, account: &str, password: &str) -> CoreResult<(i32, Vec<u8>)> {
        self.write_input(account.as_bytes())?;
        self.write_scratch(password.as_bytes())?;
        let code = self.call_i32("begin_login")?;
        let bytes = if code == 0 {
            self.read_output()?
        } else {
            Vec::new()
        };
        Ok((code, bytes))
    }

    pub fn handle_gxx_packet(
        &mut self,
        encrypted: bool,
        frame: &[u8],
    ) -> CoreResult<(i32, Vec<u8>)> {
        self.write_input(frame)?;
        let code = self.call_i32_to_i32("handle_gxx_packet", i32::from(encrypted))?;
        let bytes = if code == 0 {
            let size = self.call_i32("output_size")?;
            if size > 0 {
                self.read_output()?
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };
        Ok((code, bytes))
    }

    pub fn generate_captcha_key(&mut self) -> CoreResult<String> {
        self.call_void("generate_captcha_key")?;
        let bytes = self.read_info()?;
        String::from_utf8(bytes)
            .map_err(|err| AvatarError::Internal(format!("captcha key was not UTF-8: {err}")))
    }

    pub fn retry_with_captcha(
        &mut self,
        captcha_key: &str,
        answer: &str,
    ) -> CoreResult<(i32, Vec<u8>)> {
        self.write_input(format!("{captcha_key}\n{answer}").as_bytes())?;
        let code = self.call_i32("retry_with_captcha")?;
        let bytes = if code == 0 {
            self.read_output()?
        } else {
            Vec::new()
        };
        Ok((code, bytes))
    }

    /// Returns `Ok(Some((width, height)))` for an accepted image.
    pub fn validate_image(&mut self, image: &[u8]) -> CoreResult<Option<(u32, u32)>> {
        self.write_input(image)?;
        let value = self.call_i32("validate_input_image")?;
        if value < 0 {
            return Ok(None);
        }
        let value = value as u32;
        Ok(Some((value / 100_000, value % 100_000)))
    }

    pub fn prepare_upload(&mut self, image: &[u8], model: &str) -> CoreResult<(i32, Vec<u8>)> {
        self.write_input(image)?;
        self.write_scratch(model.as_bytes())?;
        let code = self.call_i32("load_image")?;
        let bytes = if code == 0 {
            self.read_output()?
        } else {
            Vec::new()
        };
        Ok((code, bytes))
    }

    pub fn upload_header(&mut self, status: u16, body: &[u8]) -> CoreResult<i32> {
        self.write_input(body)?;
        self.call_i32_to_i32("upload_header", i32::from(status))
    }

    pub fn upload_next_chunk(&mut self) -> CoreResult<Option<UploadChunk>> {
        if self.call_i32("upload_next_chunk")? != 1 {
            return Ok(None);
        }
        let body = self.read_output()?;
        let path = self.read_string("upload_chunk_path_ptr", "upload_chunk_path_size")?;
        Ok(Some(UploadChunk { path, body }))
    }

    pub fn upload_chunk_reply(&mut self, status: u16, body: &[u8]) -> CoreResult<i32> {
        self.write_input(body)?;
        self.call_i32_to_i32("upload_chunk_reply", i32::from(status))
    }

    pub fn build_user_info_update(&mut self) -> CoreResult<(i32, Vec<u8>)> {
        let code = self.call_i32("build_user_info_update")?;
        let bytes = if code == 0 {
            self.read_output()?
        } else {
            Vec::new()
        };
        Ok((code, bytes))
    }
}

fn checked_range(ptr: i32, len: i32, limit: usize) -> Option<std::ops::Range<usize>> {
    let start = usize::try_from(ptr).ok()?;
    let len = usize::try_from(len).ok()?;
    let end = start.checked_add(len)?;
    (end <= limit).then_some(start..end)
}

fn wasm_error(context: &str, err: impl fmt::Display) -> AvatarError {
    AvatarError::Internal(format!("signing module {context}: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_loads_and_exposes_protocol_constants() {
        let mut backend = Backend::new().expect("backend");
        assert_eq!(backend.version().unwrap(), "1.0");
        assert_eq!(
            backend.gxx_host().unwrap(),
            ("mconnect.gxx.garenanow.com".to_string(), 19000)
        );
        let upload = backend.upload_target().unwrap();
        assert_eq!(upload.host, "f.gxx.garenanow.com");
        assert_eq!(upload.path, "/upload");
        assert_eq!(upload.timeout_ms, 20_000);
        assert_eq!(backend.stage().unwrap(), 0);
    }

    #[test]
    fn login_packet_is_produced_without_network() {
        let mut backend = Backend::new().unwrap();
        backend.reset().unwrap();
        let (code, packet) = backend
            .start_login("this_is_not_a_real_account", "this_is_not_a_real_password")
            .unwrap();
        assert_eq!(code, 0);
        assert!(packet.len() > 8);
        let frame_len = u32::from_le_bytes(packet[..4].try_into().unwrap()) as usize;
        assert_eq!(packet.len(), frame_len + 4);
        assert_eq!(backend.stage().unwrap(), 1);
        backend.reset().unwrap();
        assert_eq!(backend.stage().unwrap(), 0);
    }

    #[test]
    fn validates_png_and_jpeg_fixtures() {
        let mut backend = Backend::new().unwrap();
        let png = include_bytes!("../tests/fixtures/avatar_512.png");
        let jpg = include_bytes!("../tests/fixtures/avatar_512.jpg");
        assert_eq!(backend.validate_image(png).unwrap(), Some((512, 512)));
        assert_eq!(backend.validate_image(jpg).unwrap(), Some((512, 512)));
        assert_eq!(backend.validate_image(b"not an image").unwrap(), None);
    }
}
