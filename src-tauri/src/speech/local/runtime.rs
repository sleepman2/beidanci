//! Kitten Pico 的 CPU 推理与 ONNX Runtime 原生资源生命周期。
use std::{
    ffi::CStr,
    mem::{align_of, size_of, size_of_val},
    path::Path,
    ptr::{self, NonNull},
    slice,
};

use libloading::Library;
use ort_sys::{
    ExecutionMode, ONNXTensorElementDataType, OrtAllocatorType, OrtApi, OrtApiBase, OrtEnv,
    OrtLoggingLevel, OrtMemType, OrtMemoryInfo, OrtSession, OrtStatusPtr, OrtValue,
    ORT_API_VERSION,
};

/// 采用实验基线的两个算子内线程，包含调用线程。
const INTRA_THREADS: i32 = 2;

/// 原生句柄由同一版 API 的对应函数释放，包含部分初始化失败的情况。
struct Handle<T> {
    /// 分配前为空，成功后由此实例独占。
    ptr: *mut T,
    /// 与句柄类型匹配的 ORT 释放函数。
    release: unsafe extern "system" fn(*mut T),
}

impl<T> Handle<T> {
    /// 初始化用于接收 ORT 输出的句柄，调用者须保证释放函数所属库存活。
    fn empty(release: unsafe extern "system" fn(*mut T)) -> Self {
        Self {
            ptr: ptr::null_mut(),
            release,
        }
    }
}

impl<T> Drop for Handle<T> {
    /// 清理 ORT 已经写入的句柄。
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            // SAFETY: 指针是相应 ORT 调用写入的，且所属动态库仍存活。
            unsafe { (self.release)(self.ptr) };
        }
    }
}

/// 独占单个 CPU 会话，字段按声明顺序释放，动态库最后退出。
pub(super) struct CpuSession {
    /// 模型会话，先于环境销毁。
    session: Handle<OrtSession>,
    /// 描述借用的 CPU 输入缓冲区。
    memory: Handle<OrtMemoryInfo>,
    /// 运行环境的生命周期覆盖模型会话。
    _environment: Handle<OrtEnv>,
    /// API 表指向已加载库中的静态数据。
    api: NonNull<OrtApi>,
    /// 保持所有原生指针所引用的动态库有效。
    _library: Library,
}

// SAFETY: 会话独占，调用方持有串行锁。ORT 句柄无线程亲和性，线程之间仅移动所有权。
unsafe impl Send for CpuSession {}

impl CpuSession {
    /// 通过语音包指定路径加载 API 22，保留平台加载错误和 ORT 初始化错误。
    pub(super) fn open(path: &Path, model: &[u8]) -> Result<Self, String> {
        let library = open_library(path)?;
        // SAFETY: 固定语音包提供 ORT 库，该导出符号的签名由 ORT C ABI 定义。
        unsafe {
            let get_base: libloading::Symbol<unsafe extern "system" fn() -> *const OrtApiBase> =
                library.get(b"OrtGetApiBase\0").map_err(|err| {
                    format!(
                        "本地语音运行库缺少 OrtGetApiBase（{}）：{err}",
                        path.display()
                    )
                })?;
            let base = get_base().as_ref().ok_or("本地语音运行库的入口无效。")?;
            let api = NonNull::new((base.GetApi)(ORT_API_VERSION).cast_mut()).ok_or_else(|| {
                let version = (base.GetVersionString)();
                let version = if version.is_null() {
                    "未知版本".into()
                } else {
                    CStr::from_ptr(version).to_string_lossy()
                };
                format!("本地语音运行库 {version} 不支持所需的 ORT API {ORT_API_VERSION}。")
            })?;
            let functions = api.as_ref();
            let mut environment = Handle::empty(functions.ReleaseEnv);
            check(
                functions,
                (functions.CreateEnv)(
                    OrtLoggingLevel::ORT_LOGGING_LEVEL_ERROR,
                    c"beidanci-local".as_ptr(),
                    &mut environment.ptr,
                ),
                "创建环境",
            )?;
            check(
                functions,
                (functions.DisableTelemetryEvents)(environment.ptr),
                "关闭遥测",
            )?;

            let mut options = Handle::empty(functions.ReleaseSessionOptions);
            check(
                functions,
                (functions.CreateSessionOptions)(&mut options.ptr),
                "创建会话选项",
            )?;
            // Android ARMv7 上，随包 ORT 1.22 的图优化会在加载 Pico 时触发未对齐访问。
            #[cfg(all(target_os = "android", target_arch = "arm"))]
            check(
                functions,
                (functions.SetSessionGraphOptimizationLevel)(
                    options.ptr,
                    ort_sys::GraphOptimizationLevel::ORT_DISABLE_ALL,
                ),
                "关闭 ARMv7 图优化",
            )?;
            check(
                functions,
                (functions.SetSessionExecutionMode)(options.ptr, ExecutionMode::ORT_SEQUENTIAL),
                "设置串行图执行",
            )?;
            check(
                functions,
                (functions.SetIntraOpNumThreads)(options.ptr, INTRA_THREADS),
                "设置推理线程",
            )?;
            check(
                functions,
                (functions.SetInterOpNumThreads)(options.ptr, 1),
                "设置图调度线程",
            )?;
            for key in [
                c"session.intra_op.allow_spinning",
                c"session.inter_op.allow_spinning",
            ] {
                check(
                    functions,
                    (functions.AddSessionConfigEntry)(options.ptr, key.as_ptr(), c"0".as_ptr()),
                    "关闭推理线程忙等",
                )?;
            }
            check(
                functions,
                (functions.DisableCpuMemArena)(options.ptr),
                "关闭 CPU 内存池",
            )?;
            check(
                functions,
                (functions.DisableMemPattern)(options.ptr),
                "关闭内存分配模式缓存",
            )?;

            let mut memory = Handle::empty(functions.ReleaseMemoryInfo);
            check(
                functions,
                (functions.CreateCpuMemoryInfo)(
                    OrtAllocatorType::OrtDeviceAllocator,
                    OrtMemType::OrtMemTypeDefault,
                    &mut memory.ptr,
                ),
                "创建输入缓冲区描述",
            )?;
            let mut session = Handle::empty(functions.ReleaseSession);
            check(
                functions,
                (functions.CreateSessionFromArray)(
                    environment.ptr,
                    model.as_ptr().cast(),
                    model.len(),
                    options.ptr,
                    &mut session.ptr,
                ),
                "加载 Pico INT4 模型",
            )?;
            drop(options);

            Ok(Self {
                session,
                memory,
                _environment: environment,
                api,
                _library: library,
            })
        }
    }

    /// 推理一段音素，校验张量后将有效波形交给调用方编码。
    pub(super) fn infer(
        &mut self,
        ids: &mut [i64],
        style: &mut [f32],
        speed: f32,
        wav: &mut Vec<u8>,
    ) -> Result<(), String> {
        use ONNXTensorElementDataType::{
            ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT as FLOAT,
            ONNX_TENSOR_ELEMENT_DATA_TYPE_INT64 as INT64,
        };

        let mut rate = [speed];
        let tokens = ids.len();
        // SAFETY: API 表由 self 持有的库提供，输入缓冲区在 Run 及输入句柄销毁前有效。
        unsafe {
            let api = self.api.as_ref();
            let ids = self.input(ids, &[1, tokens as i64], INT64)?;
            let style = self.input(style, &[1, 256], FLOAT)?;
            let speed = self.input(&mut rate, &[1], FLOAT)?;
            let values = [
                ids.ptr.cast_const(),
                style.ptr.cast_const(),
                speed.ptr.cast_const(),
            ];
            let names = [c"input_ids".as_ptr(), c"style".as_ptr(), c"speed".as_ptr()];
            let outputs = [c"waveform".as_ptr(), c"durations".as_ptr()];
            let mut result = [ptr::null_mut(); 2];
            let status = (api.Run)(
                self.session.ptr,
                ptr::null(),
                names.as_ptr(),
                values.as_ptr(),
                values.len(),
                outputs.as_ptr(),
                outputs.len(),
                result.as_mut_ptr(),
            );
            let audio = Handle {
                ptr: result[0],
                release: api.ReleaseValue,
            };
            let durations = Handle {
                ptr: result[1],
                release: api.ReleaseValue,
            };
            check(api, status, "执行 Pico 推理")?;

            let audio = read_output::<f32>(api, &audio, FLOAT, super::wave::MAX_SEGMENT_SAMPLES)?;
            let durations = read_output::<i64>(api, &durations, INT64, tokens)?;
            if durations.len() != tokens {
                return Err("Pico 模型的时长张量与输入长度不符。".into());
            }
            super::wave::append(wav, audio, durations)
        }
    }

    /// 从调用者持有的可写缓冲区构造 ORT 输入，形状与元素类型须匹配。
    unsafe fn input<T>(
        &self,
        data: &mut [T],
        shape: &[i64],
        element: ONNXTensorElementDataType,
    ) -> Result<Handle<OrtValue>, String> {
        let api = self.api.as_ref();
        let mut value = Handle::empty(api.ReleaseValue);
        check(
            api,
            (api.CreateTensorWithDataAsOrtValue)(
                self.memory.ptr,
                data.as_mut_ptr().cast(),
                size_of_val(data),
                shape.as_ptr(),
                shape.len(),
                element,
                &mut value.ptr,
            ),
            "构造输入张量",
        )?;
        Ok(value)
    }
}

/// 加载已校验的运行库。Android 的 soname 原样交给应用的动态库命名空间。
fn open_library(path: &Path) -> Result<Library, String> {
    #[cfg(target_os = "windows")]
    let result = {
        use libloading::os::windows::{
            Library as WindowsLibrary, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
        };
        // SAFETY: pack 提供经验证的绝对路径，依赖先在运行库目录内查找。
        unsafe {
            WindowsLibrary::load_with_flags(
                path,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
            )
        }
        .map(Library::from)
    };

    #[cfg(unix)]
    let result = {
        use libloading::os::unix::{Library as UnixLibrary, RTLD_LOCAL, RTLD_NOW};
        // SAFETY: pack 提供已验证的绝对路径，或 Android 中由 APK 提供的固定 soname。
        // 立即解析依赖符号，确保缺失依赖在这里报告。
        unsafe { UnixLibrary::open(Some(path), RTLD_LOCAL | RTLD_NOW) }.map(Library::from)
    };

    result.map_err(|err| {
        #[cfg(target_os = "windows")]
        let help = "请修复语音包并检查 x64 Visual C++ 运行库。";
        #[cfg(not(target_os = "windows"))]
        let help = "请检查语音包版本与设备架构。";
        format!("无法加载本地语音运行库。{help}（{err}）")
    })
}

/// 提取原生诊断并立即释放状态对象。
fn check(api: &OrtApi, status: OrtStatusPtr, action: &str) -> Result<(), String> {
    if status.0.is_null() {
        return Ok(());
    }
    // SAFETY: 非空状态和消息由同一 API 分配，消息复制后再释放状态。
    unsafe {
        let message = CStr::from_ptr((api.GetErrorMessage)(status.0))
            .to_string_lossy()
            .into_owned();
        (api.ReleaseStatus)(status.0);
        Err(format!("本地语音{action}失败：{message}"))
    }
}

/// 校验 ORT 返回的 CPU 一维张量，T 须对应 element，借用不超过输出句柄。
unsafe fn read_output<'a, T>(
    api: &OrtApi,
    value: &'a Handle<OrtValue>,
    element: ONNXTensorElementDataType,
    max_len: usize,
) -> Result<&'a [T], String> {
    if value.ptr.is_null() {
        return Err("Pico 模型未返回输出张量。".into());
    }
    let mut shape = Handle::empty(api.ReleaseTensorTypeAndShapeInfo);
    check(
        api,
        (api.GetTensorTypeAndShape)(value.ptr, &mut shape.ptr),
        "读取输出形状",
    )?;
    let mut kind = ONNXTensorElementDataType::ONNX_TENSOR_ELEMENT_DATA_TYPE_UNDEFINED;
    let mut rank = 0;
    let mut len = 0;
    check(
        api,
        (api.GetTensorElementType)(shape.ptr, &mut kind),
        "读取输出类型",
    )?;
    check(
        api,
        (api.GetDimensionsCount)(shape.ptr, &mut rank),
        "读取输出维数",
    )?;
    check(
        api,
        (api.GetTensorShapeElementCount)(shape.ptr, &mut len),
        "读取输出长度",
    )?;
    if kind != element
        || rank != 1
        || len == 0
        || len > max_len
        || len > isize::MAX as usize / size_of::<T>()
    {
        return Err("Pico 模型的输出张量规格有误。".into());
    }
    let mut data = ptr::null_mut();
    check(
        api,
        (api.GetTensorMutableData)(value.ptr, &mut data),
        "读取输出缓冲区",
    )?;
    if data.is_null() || data.addr() % align_of::<T>() != 0 {
        return Err("Pico 模型的输出缓冲区无效。".into());
    }
    Ok(slice::from_raw_parts(data.cast(), len))
}
