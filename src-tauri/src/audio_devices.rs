//! Windows 播放（render）裝置列舉：WASAPI MMDevice API 原生 FFI。
//!
//! 用戶要求播放裝置清單要讀到 Windows 系統實際連接咗咩裝置
//! （好似 Spotify Connect 咁列出真名），唔係 WebView2
//! enumerateDevices 嗰種冇麥克風權限就得空白標籤嘅清單。
//!
//! 做法跟 discord.rs 一樣：raw COM FFI 直接宣告，唔加新 crate
//! （windows crate 好大，為咗列舉裝置唔值得）。只用
//! IMMDeviceEnumerator::EnumAudioEndpoints(eRender,
//! DEVICE_STATE_ACTIVE) + GetDefaultAudioEndpoint(eRender,
//! eMultimedia)，每部裝置讀 GetId + PKEY_Device_FriendlyName。
//!
//! 切換輸出（v1.0.15）：用戶要求完全唔經咪高峰/錄音授權，
//! 淨係切換聲音輸出。WebView2 冇 selectAudioOutput，
//! enumerateDevices 標籤又要麥克風權限，setSinkId 條路非經
//! 咪不可，所以改原生：IPolicyConfig::SetDefaultEndpoint
//! （未公開介面，EarTrumpet/SoundSwitch 同類做法）將揀中裝置
//! 設做 Windows 預設輸出（eConsole + eMultimedia，唔郁
//! eCommunications）。副作用講明：成個 Windows 預設跟住改，
//! 其他程式（冇 per-app 指定嗰啲）一齊跟。per-app 路由綁
//! msedgewebview2.exe 會影響其他 WebView2 程式，唔用。
//!
//! Windows-only：非 Windows 回傳空清單（前端會退返瀏覽器清單）。
//! Linux VM 編譯唔到 cfg(windows) 部分，要 Windows build 先證明到。

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct AudioDevice {
    /// WASAPI endpoint id（{0.0.0.00000000}.{guid} 形式）。
    pub id: String,
    /// PKEY_Device_FriendlyName，例如「喇叭 (Realtek(R) Audio)」。
    pub name: String,
    /// 係咪系統預設多媒體播放裝置。
    pub is_default: bool,
    /// IMMDevice::GetState（1 = ACTIVE）。
    pub state: u32,
}

#[cfg(windows)]
mod win {
    use super::AudioDevice;
    use std::ffi::c_void;
    use std::ptr::null_mut;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    const CLSID_MMDEVICE_ENUMERATOR: Guid = Guid {
        data1: 0xBCDE_0395,
        data2: 0xE52F,
        data3: 0x467C,
        data4: [0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E],
    };
    const IID_IMMDEVICE_ENUMERATOR: Guid = Guid {
        data1: 0xA956_64D2,
        data2: 0x9614,
        data3: 0x4F35,
        data4: [0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6],
    };
    /// PKEY_Device_FriendlyName 的 fmtid；pid = 14。
    const PKEY_DEVICE_FRIENDLY_NAME_FMTID: Guid = Guid {
        data1: 0xA45C_254E,
        data2: 0xDF1C,
        data3: 0x4EFD,
        data4: [0x80, 0x20, 0x67, 0xD1, 0x46, 0xA8, 0x50, 0xE0],
    };

    #[repr(C)]
    struct PropertyKey {
        fmtid: Guid,
        pid: u32,
    }

    /// PROPVARIANT（64 位元 16 bytes）：vt + 3 個 reserved u16 +
    /// 8 bytes union。VT_LPWSTR = 31 時 union 係 *mut u16。
    #[repr(C)]
    struct PropVariant {
        vt: u16,
        reserved: [u16; 3],
        value: *mut u16,
        extra: usize,
    }

    type HResult = i32;
    const S_OK: HResult = 0;
    const CLSCTX_ALL: u32 = 0x17;
    const COINIT_MULTITHREADED: u32 = 0x0;
    const E_RENDER: u32 = 0;
    const E_MULTIMEDIA: u32 = 1;
    const DEVICE_STATE_ACTIVE: u32 = 0x1;
    const STGM_READ: u32 = 0x0;
    const VT_LPWSTR: u16 = 31;

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, dw_co_init: u32) -> HResult;
        fn CoUninitialize();
        fn CoCreateInstance(
            rclsid: *const Guid,
            p_unk_outer: *mut c_void,
            dw_cls_context: u32,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> HResult;
        fn CoTaskMemFree(pv: *mut c_void);
    }

    /// COM 物件指標包裝：drop 時經 vtable 第 3 個槽（Release）釋放。
    struct ComPtr(*mut c_void);

    impl ComPtr {
        fn as_ptr(&self) -> *mut c_void {
            self.0
        }
        /// 讀 vtable 第 index 個函式指標。
        unsafe fn vtbl_fn(&self, index: usize) -> *const c_void {
            let vtbl = *(self.0 as *const *const *const c_void);
            *vtbl.add(index)
        }
    }

    impl Drop for ComPtr {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let release: unsafe extern "system" fn(*mut c_void) -> u32 =
                        std::mem::transmute(self.vtbl_fn(2));
                    release(self.0);
                }
            }
        }
    }

    unsafe fn wide_to_string(ptr: *const u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    }

    /// IMMDevice::GetId（vtable 5）+ GetState（vtable 6）+
    /// OpenPropertyStore（vtable 4）讀 FriendlyName。
    unsafe fn read_device(device: &ComPtr, default_id: &str) -> Option<AudioDevice> {
        let get_id: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> HResult =
            std::mem::transmute(device.vtbl_fn(5));
        let mut id_ptr: *mut u16 = null_mut();
        if get_id(device.as_ptr(), &mut id_ptr) != S_OK || id_ptr.is_null() {
            return None;
        }
        let id = wide_to_string(id_ptr);
        CoTaskMemFree(id_ptr as *mut c_void);
        if id.is_empty() {
            return None;
        }

        let get_state: unsafe extern "system" fn(*mut c_void, *mut u32) -> HResult =
            std::mem::transmute(device.vtbl_fn(6));
        let mut state: u32 = 0;
        get_state(device.as_ptr(), &mut state);

        let mut name = String::new();
        let open_store: unsafe extern "system" fn(
            *mut c_void,
            u32,
            *mut *mut c_void,
        ) -> HResult = std::mem::transmute(device.vtbl_fn(4));
        let mut store_ptr: *mut c_void = null_mut();
        if open_store(device.as_ptr(), STGM_READ, &mut store_ptr) == S_OK
            && !store_ptr.is_null()
        {
            let store = ComPtr(store_ptr);
            // IPropertyStore::GetValue（vtable 5）
            let get_value: unsafe extern "system" fn(
                *mut c_void,
                *const PropertyKey,
                *mut PropVariant,
            ) -> HResult = std::mem::transmute(store.vtbl_fn(5));
            let key = PropertyKey {
                fmtid: PKEY_DEVICE_FRIENDLY_NAME_FMTID,
                pid: 14,
            };
            let mut value = PropVariant {
                vt: 0,
                reserved: [0; 3],
                value: null_mut(),
                extra: 0,
            };
            if get_value(store.as_ptr(), &key, &mut value) == S_OK {
                if value.vt == VT_LPWSTR && !value.value.is_null() {
                    name = wide_to_string(value.value);
                }
                if value.vt == VT_LPWSTR && !value.value.is_null() {
                    CoTaskMemFree(value.value as *mut c_void);
                }
            }
        }
        if name.is_empty() {
            name = id.clone();
        }
        Some(AudioDevice {
            is_default: id == default_id,
            id,
            name,
            state,
        })
    }

    pub fn list_render_devices() -> Result<Vec<AudioDevice>, String> {
        unsafe {
            // Tauri 指令喺邊條執行緒行唔保證；自己 CoInitializeEx
            // （MTA），S_FALSE（已初始化）都當成功，完咗 CoUninitialize
            // 平衡返。RPC_E_CHANGED_MODE（已用另一模式初始化）就照行，
            // COM 物件本身跨 apartment 用唔到嗰陣下面會失敗回報。
            let hr_init = CoInitializeEx(null_mut(), COINIT_MULTITHREADED);
            let need_uninit = hr_init == S_OK || hr_init == 1; // S_OK / S_FALSE
            let result = list_inner();
            if need_uninit {
                CoUninitialize();
            }
            result
        }
    }

    unsafe fn list_inner() -> Result<Vec<AudioDevice>, String> {
        let mut enum_ptr: *mut c_void = null_mut();
        let hr = CoCreateInstance(
            &CLSID_MMDEVICE_ENUMERATOR,
            null_mut(),
            CLSCTX_ALL,
            &IID_IMMDEVICE_ENUMERATOR,
            &mut enum_ptr,
        );
        if hr != S_OK || enum_ptr.is_null() {
            return Err(format!("無法建立裝置列舉器（HRESULT {:#010x}）", hr as u32));
        }
        let enumerator = ComPtr(enum_ptr);

        // 預設裝置 id（GetDefaultAudioEndpoint，vtable 4）。
        let mut default_id = String::new();
        let get_default: unsafe extern "system" fn(
            *mut c_void,
            u32,
            u32,
            *mut *mut c_void,
        ) -> HResult = std::mem::transmute(enumerator.vtbl_fn(4));
        let mut default_ptr: *mut c_void = null_mut();
        if get_default(
            enumerator.as_ptr(),
            E_RENDER,
            E_MULTIMEDIA,
            &mut default_ptr,
        ) == S_OK
            && !default_ptr.is_null()
        {
            let default_device = ComPtr(default_ptr);
            if let Some(d) = read_device(&default_device, "") {
                default_id = d.id;
            }
        }

        // EnumAudioEndpoints（vtable 3）：只列 ACTIVE 嘅 render 裝置，
        // 即係 Windows 設定入面見到、連接緊嘅嗰啲。
        let enum_endpoints: unsafe extern "system" fn(
            *mut c_void,
            u32,
            u32,
            *mut *mut c_void,
        ) -> HResult = std::mem::transmute(enumerator.vtbl_fn(3));
        let mut coll_ptr: *mut c_void = null_mut();
        let hr = enum_endpoints(
            enumerator.as_ptr(),
            E_RENDER,
            DEVICE_STATE_ACTIVE,
            &mut coll_ptr,
        );
        if hr != S_OK || coll_ptr.is_null() {
            return Err(format!("無法列舉播放裝置（HRESULT {:#010x}）", hr as u32));
        }
        let collection = ComPtr(coll_ptr);

        // IMMDeviceCollection::GetCount（vtable 3）/ Item（vtable 4）。
        let get_count: unsafe extern "system" fn(*mut c_void, *mut u32) -> HResult =
            std::mem::transmute(collection.vtbl_fn(3));
        let mut count: u32 = 0;
        if get_count(collection.as_ptr(), &mut count) != S_OK {
            return Err("無法讀取播放裝置數量".to_string());
        }
        let item: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> HResult =
            std::mem::transmute(collection.vtbl_fn(4));
        let mut devices = Vec::new();
        for i in 0..count {
            let mut dev_ptr: *mut c_void = null_mut();
            if item(collection.as_ptr(), i, &mut dev_ptr) == S_OK && !dev_ptr.is_null() {
                let device = ComPtr(dev_ptr);
                if let Some(d) = read_device(&device, &default_id) {
                    devices.push(d);
                }
            }
        }
        // 預設裝置排最前，其餘跟系統列舉次序。
        devices.sort_by_key(|d| !d.is_default);
        Ok(devices)
    }
    /// CPolicyConfigClient {870AF99C-171D-4F9E-AF0D-E63DF40C2BC9}。
    /// v1.0.18 修復：之前 data4 誤寫成 90 83 F5 37 7E 6A 35 55，
    /// 用戶實測 CoCreateInstance 回 REGDB_E_CLASSNOTREG
    /// (0x80040154)——CLSID 唔存在自然建立唔到介面。
    const CLSID_POLICY_CONFIG_CLIENT: Guid = Guid {
        data1: 0x870A_F99C,
        data2: 0x171D,
        data3: 0x4F9E,
        data4: [0xAF, 0x0D, 0xE6, 0x3D, 0xF4, 0x0C, 0x2B, 0xC9],
    };
    /// IPolicyConfig {F8679F50-850A-41CF-9C72-430F290290C8}（Win7+）。
    const IID_IPOLICY_CONFIG: Guid = Guid {
        data1: 0xF867_9F50,
        data2: 0x850A,
        data3: 0x41CF,
        data4: [0x9C, 0x72, 0x43, 0x0F, 0x29, 0x02, 0x90, 0xC8],
    };
    /// 後備：CPolicyConfigVistaClient
    /// {294935CE-F637-4E7C-A41B-AB255460B862} +
    /// IPolicyConfigVista {568B9108-44BF-40B4-9006-86AFE5B5A620}。
    /// CLSID 同 IID 必須成套配對，混搭會 E_NOINTERFACE。
    /// Vista 變體 SetDefaultEndpoint 喺 vtable 12（Win7+ 係 13，
    /// 因為多咗一個方法）。主介面建立失敗先試呢套。
    const CLSID_POLICY_CONFIG_VISTA_CLIENT: Guid = Guid {
        data1: 0x2949_35CE,
        data2: 0xF637,
        data3: 0x4E7C,
        data4: [0xA4, 0x1B, 0xAB, 0x25, 0x54, 0x60, 0xB8, 0x62],
    };
    const IID_IPOLICY_CONFIG_VISTA: Guid = Guid {
        data1: 0x568B_9108,
        data2: 0x44BF,
        data3: 0x40B4,
        data4: [0x90, 0x06, 0x86, 0xAF, 0xE5, 0xB5, 0xA6, 0x20],
    };
    const E_CONSOLE: u32 = 0;
    const E_COMMUNICATIONS: u32 = 2;

    /// IPolicyConfig::SetDefaultEndpoint（vtable 13，Win7+ 變體；
    /// Vista 變體係 12，唔支援咁舊）。三個 role 全設
    /// （eConsole / eMultimedia / eCommunications）：WebView2
    /// 音訊串流用邊個 role 唔保證，淨設兩個有機會切咗系統
    /// 預設但串流仲跟舊裝置。設完再讀返預設裝置驗證，
    /// 唔好 SetDefaultEndpoint 回 S_OK 就當成功——用戶實測
    /// 撳完冇反應，舊版又吞咗 HRESULT 冇得查。
    pub fn set_default_render_device(device_id: &str) -> Result<String, String> {
        unsafe {
            let hr_init = CoInitializeEx(null_mut(), COINIT_MULTITHREADED);
            let need_uninit = hr_init == S_OK || hr_init == 1;
            let result = set_default_inner(device_id);
            if need_uninit {
                CoUninitialize();
            }
            result
        }
    }

    unsafe fn set_default_inner(device_id: &str) -> Result<String, String> {
        // 先驗證 endpoint id 真係存在（IMMDeviceEnumerator::
        // GetDevice，vtable 5）：id 格式 / 裝置已拔走嗰陣
        // SetDefaultEndpoint 可能靜默唔生效，呢度先捉到。
        let mut enum_ptr: *mut c_void = null_mut();
        let hr = CoCreateInstance(
            &CLSID_MMDEVICE_ENUMERATOR,
            null_mut(),
            CLSCTX_ALL,
            &IID_IMMDEVICE_ENUMERATOR,
            &mut enum_ptr,
        );
        if hr != S_OK || enum_ptr.is_null() {
            return Err(format!("無法建立裝置列舉器（HRESULT {:#010x}）", hr as u32));
        }
        let enumerator = ComPtr(enum_ptr);
        let wide: Vec<u16> = device_id.encode_utf16().chain(std::iter::once(0)).collect();
        let get_device: unsafe extern "system" fn(*mut c_void, *const u16, *mut *mut c_void) -> HResult =
            std::mem::transmute(enumerator.vtbl_fn(5));
        let mut dev_ptr: *mut c_void = null_mut();
        let hr = get_device(enumerator.as_ptr(), wide.as_ptr(), &mut dev_ptr);
        if hr != S_OK || dev_ptr.is_null() {
            return Err(format!(
                "找不到目標輸出裝置（GetDevice HRESULT {:#010x}，id={}）",
                hr as u32, device_id
            ));
        }
        drop(ComPtr(dev_ptr));

        // 先試 Win7+ 主介面（vtable 13），建立失敗先試 Vista
        // 後備（vtable 12）。兩套 CLSID/IID 各自成套，唔混搭。
        let mut policy: Option<ComPtr> = None;
        let mut set_default_index = 13usize;
        let mut create_errors = Vec::new();
        for (clsid, iid, index, label) in [
            (
                &CLSID_POLICY_CONFIG_CLIENT,
                &IID_IPOLICY_CONFIG,
                13usize,
                "IPolicyConfig",
            ),
            (
                &CLSID_POLICY_CONFIG_VISTA_CLIENT,
                &IID_IPOLICY_CONFIG_VISTA,
                12usize,
                "IPolicyConfigVista",
            ),
        ] {
            let mut ptr: *mut c_void = null_mut();
            let hr = CoCreateInstance(clsid, null_mut(), CLSCTX_ALL, iid, &mut ptr);
            if hr == S_OK && !ptr.is_null() {
                policy = Some(ComPtr(ptr));
                set_default_index = index;
                break;
            }
            create_errors.push(format!("{} HRESULT {:#010x}", label, hr as u32));
        }
        let policy = match policy {
            Some(p) => p,
            None => {
                return Err(format!(
                    "無法建立裝置切換介面（{}）",
                    create_errors.join("，")
                ));
            }
        };
        let set_default: unsafe extern "system" fn(*mut c_void, *const u16, u32) -> HResult =
            std::mem::transmute(policy.vtbl_fn(set_default_index));
        let mut role_results = Vec::new();
        for (role, label) in [
            (E_CONSOLE, "eConsole"),
            (E_MULTIMEDIA, "eMultimedia"),
            (E_COMMUNICATIONS, "eCommunications"),
        ] {
            let hr = set_default(policy.as_ptr(), wide.as_ptr(), role);
            role_results.push(format!("{}={:#010x}", label, hr as u32));
            if hr != S_OK {
                return Err(format!(
                    "切換輸出裝置失敗（{}，id={}）",
                    role_results.join("，"),
                    device_id
                ));
            }
        }
        // 驗證：等系統套用完，讀返 eMultimedia 預設係咪真係
        // 變咗目標裝置。唔係就如實回錯誤連實際預設 id，
        // 前端寫入診斷行，用戶截圖就知邊一環。
        std::thread::sleep(std::time::Duration::from_millis(200));
        let get_default: unsafe extern "system" fn(
            *mut c_void,
            u32,
            u32,
            *mut *mut c_void,
        ) -> HResult = std::mem::transmute(enumerator.vtbl_fn(4));
        let mut default_ptr: *mut c_void = null_mut();
        let hr = get_default(
            enumerator.as_ptr(),
            E_RENDER,
            E_MULTIMEDIA,
            &mut default_ptr,
        );
        if hr != S_OK || default_ptr.is_null() {
            return Err(format!(
                "已呼叫切換但讀不回預設裝置（{}；GetDefaultAudioEndpoint HRESULT {:#010x}）",
                role_results.join("，"),
                hr as u32
            ));
        }
        let default_device = ComPtr(default_ptr);
        let actual_id = read_device(&default_device, "")
            .map(|d| d.id)
            .unwrap_or_default();
        if actual_id != device_id {
            return Err(format!(
                "切換未生效：系統預設仍是 {}（{}，目標 id={}）",
                actual_id,
                role_results.join("，"),
                device_id
            ));
        }
        Ok(format!(
            "已驗證系統預設變為目標裝置（{}）",
            role_results.join("，")
        ))
    }
    /// IAudioSessionManager2 {77AA99A0-1BD6-484F-8BC7-2C654C9A9B6F}
    const IID_IAUDIO_SESSION_MANAGER2: Guid = Guid {
        data1: 0x77AA_99A0, data2: 0x1BD6, data3: 0x484F,
        data4: [0x8B, 0xC7, 0x2C, 0x65, 0x4C, 0x9A, 0x9B, 0x6F],
    };
    /// IAudioSessionControl2 {BFB7FF88-7239-4FC9-8FA2-07C950BE9C6D}
    const IID_IAUDIO_SESSION_CONTROL2: Guid = Guid {
        data1: 0xBFB7_FF88, data2: 0x7239, data3: 0x4FC9,
        data4: [0x8F, 0xA2, 0x07, 0xC9, 0x50, 0xBE, 0x9C, 0x6D],
    };
    /// 本程式所有音訊工作階段共用嘅分組 GUID（自訂固定值）。
    /// WebView2 程序樹會開多個工作階段（唔同子程序／串流），
    /// 唔分組嘅話音量混音程式會逐個階段出一項，改埋同名同
    /// 圖示之後就變成幾項一模一樣嘅 Music Player（用戶截圖
    /// 見到重複）。SetGroupingParam 設同一 GUID，Windows
    /// 就會合併做一項顯示、一個音量控制。
    const SESSION_GROUPING_GUID: Guid = Guid {
        data1: 0x4D50_4C41, data2: 0x5945, data3: 0x525F,
        data4: [0x53, 0x45, 0x53, 0x53, 0x49, 0x4F, 0x4E, 0x01],
    };
    /// 音量混音身份診斷（設定 → 診斷 → 音量混音診斷）：最近一輪
    /// 核對結果。用戶截圖嗰行就知係搵唔到自家工作階段、定係
    /// SetDisplayName 俾人覆寫、定係 HRESULT 失敗，唔使估。
    static SESSION_DIAG: std::sync::Mutex<String> =
        std::sync::Mutex::new(String::new());
    /// 累計修復次數：Chromium 開新串流覆寫名／圖示／分組嗰陣
    /// 會再修，呢個數一路升就證明覆寫真係發生緊。
    static SESSION_REPAIRS: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);

    pub fn session_diag() -> String {
        SESSION_DIAG
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    fn set_session_diag(text: String) {
        if let Ok(mut g) = SESSION_DIAG.lock() {
            *g = text;
        }
    }

    #[repr(C)]
    struct ProcessEntry32W {
        size: u32,
        usage: u32,
        process_id: u32,
        default_heap_id: usize,
        module_id: u32,
        threads: u32,
        parent_process_id: u32,
        pri_class_base: i32,
        flags: u32,
        exe_file: [u16; 260],
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateToolhelp32Snapshot(flags: u32, process_id: u32) -> *mut c_void;
        fn Process32FirstW(snapshot: *mut c_void, entry: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(snapshot: *mut c_void, entry: *mut ProcessEntry32W) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn GetCurrentProcessId() -> u32;
    }

    /// 程序表：pid -> (父 pid, exe 檔名小寫)。聲音係 WebView2
    /// 子程序出嘅，Windows 音量混音程式預設顯示嗰個程序嘅名
    /// （WebView2）同通用圖示，唔係本程式，所以要逐個工作階段
    /// SetDisplayName / SetIconPath 先會顯示 Music Player。
    unsafe fn process_map() -> std::collections::HashMap<u32, (u32, String)> {
        let mut map = std::collections::HashMap::new();
        let snap = CreateToolhelp32Snapshot(0x2, 0); // TH32CS_SNAPPROCESS
        if !snap.is_null() && snap as isize != -1 {
            let mut entry = ProcessEntry32W {
                size: std::mem::size_of::<ProcessEntry32W>() as u32,
                usage: 0, process_id: 0, default_heap_id: 0, module_id: 0,
                threads: 0, parent_process_id: 0, pri_class_base: 0,
                flags: 0, exe_file: [0; 260],
            };
            if Process32FirstW(snap, &mut entry) != 0 {
                loop {
                    let name_len = entry
                        .exe_file
                        .iter()
                        .position(|c| *c == 0)
                        .unwrap_or(entry.exe_file.len());
                    let name = String::from_utf16_lossy(&entry.exe_file[..name_len])
                        .to_lowercase();
                    map.insert(entry.process_id, (entry.parent_process_id, name));
                    if Process32NextW(snap, &mut entry) == 0 { break; }
                }
            }
            CloseHandle(snap);
        }
        map
    }

    /// 本程式同其全部後代（WebView2 程序樹）嘅 pid 集合。
    fn own_process_ids(
        map: &std::collections::HashMap<u32, (u32, String)>,
        me: u32,
    ) -> std::collections::HashSet<u32> {
        let mut ids = std::collections::HashSet::new();
        ids.insert(me);
        // WebView2 程序樹最多幾層，掃幾輪收齊後代。
        for _ in 0..8 {
            let mut added = false;
            for (pid, (parent, _)) in map {
                if ids.contains(parent) && !ids.contains(pid) {
                    ids.insert(*pid);
                    added = true;
                }
            }
            if !added { break; }
        }
        ids
    }

    /// 讀工作階段字串屬性（GetDisplayName vtable 4 /
    /// GetIconPath vtable 6），讀唔到回空字串。
    unsafe fn session_string(control: &ComPtr, index: usize) -> String {
        let get: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> HResult =
            std::mem::transmute(control.vtbl_fn(index));
        let mut ptr: *mut u16 = null_mut();
        if get(control.as_ptr(), &mut ptr) != S_OK || ptr.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        while *ptr.add(len) != 0 && len < 1024 { len += 1; }
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
        CoTaskMemFree(ptr as *mut c_void);
        text
    }

    pub fn set_audio_session_identity() {
        unsafe {
            let hr_init = CoInitializeEx(null_mut(), COINIT_MULTITHREADED);
            let need_uninit = hr_init == S_OK || hr_init == 1;
            let _ = session_identity_inner();
            if need_uninit { CoUninitialize(); }
        }
    }

    unsafe fn session_identity_inner() -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let icon_path_text = format!("{},0", exe.display());
        let icon_path: Vec<u16> = icon_path_text
            .encode_utf16().chain(std::iter::once(0)).collect();
        let display_name: Vec<u16> = "Music Player"
            .encode_utf16().chain(std::iter::once(0)).collect();
        let map = process_map();
        let me = GetCurrentProcessId();
        let own = own_process_ids(&map, me);
        let mut total_sessions = 0usize;
        let mut matched = 0usize;
        let mut repaired_this_round = 0usize;
        let mut last_name = String::new();
        let mut last_pid = 0u32;
        let mut last_exe = String::new();
        let mut last_hrs = String::new();

        let mut enum_ptr: *mut c_void = null_mut();
        if CoCreateInstance(&CLSID_MMDEVICE_ENUMERATOR, null_mut(), CLSCTX_ALL,
            &IID_IMMDEVICE_ENUMERATOR, &mut enum_ptr) != S_OK || enum_ptr.is_null() {
            set_session_diag("音量混音身份：無法建立裝置列舉器。".to_string());
            return Err("enumerator".into());
        }
        let enumerator = ComPtr(enum_ptr);
        let enum_endpoints: unsafe extern "system" fn(*mut c_void, u32, u32, *mut *mut c_void) -> HResult =
            std::mem::transmute(enumerator.vtbl_fn(3));
        let mut coll_ptr: *mut c_void = null_mut();
        if enum_endpoints(enumerator.as_ptr(), E_RENDER, DEVICE_STATE_ACTIVE, &mut coll_ptr) != S_OK
            || coll_ptr.is_null() {
            set_session_diag("音量混音身份：無法列舉播放裝置。".to_string());
            return Err("endpoints".into());
        }
        let collection = ComPtr(coll_ptr);
        let get_count: unsafe extern "system" fn(*mut c_void, *mut u32) -> HResult =
            std::mem::transmute(collection.vtbl_fn(3));
        let item: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> HResult =
            std::mem::transmute(collection.vtbl_fn(4));
        let mut dev_count: u32 = 0;
        if get_count(collection.as_ptr(), &mut dev_count) != S_OK { return Err("count".into()); }
        for d in 0..dev_count {
            let mut dev_ptr: *mut c_void = null_mut();
            if item(collection.as_ptr(), d, &mut dev_ptr) != S_OK || dev_ptr.is_null() { continue; }
            let device = ComPtr(dev_ptr);
            // IMMDevice::Activate（vtable 3）
            let activate: unsafe extern "system" fn(*mut c_void, *const Guid, u32, *mut c_void, *mut *mut c_void) -> HResult =
                std::mem::transmute(device.vtbl_fn(3));
            let mut mgr_ptr: *mut c_void = null_mut();
            if activate(device.as_ptr(), &IID_IAUDIO_SESSION_MANAGER2, CLSCTX_ALL,
                null_mut(), &mut mgr_ptr) != S_OK || mgr_ptr.is_null() { continue; }
            let manager = ComPtr(mgr_ptr);
            // IAudioSessionManager2::GetSessionEnumerator（vtable 5）
            let get_sessions: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HResult =
                std::mem::transmute(manager.vtbl_fn(5));
            let mut sess_enum_ptr: *mut c_void = null_mut();
            if get_sessions(manager.as_ptr(), &mut sess_enum_ptr) != S_OK
                || sess_enum_ptr.is_null() { continue; }
            let sess_enum = ComPtr(sess_enum_ptr);
            let sess_count_fn: unsafe extern "system" fn(*mut c_void, *mut i32) -> HResult =
                std::mem::transmute(sess_enum.vtbl_fn(3));
            let get_session: unsafe extern "system" fn(*mut c_void, i32, *mut *mut c_void) -> HResult =
                std::mem::transmute(sess_enum.vtbl_fn(4));
            let mut sess_count: i32 = 0;
            if sess_count_fn(sess_enum.as_ptr(), &mut sess_count) != S_OK { continue; }
            for i in 0..sess_count {
                let mut ctrl_ptr: *mut c_void = null_mut();
                if get_session(sess_enum.as_ptr(), i, &mut ctrl_ptr) != S_OK
                    || ctrl_ptr.is_null() { continue; }
                let control = ComPtr(ctrl_ptr);
                total_sessions += 1;
                // QueryInterface IAudioSessionControl2（vtable 0）
                let qi: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> HResult =
                    std::mem::transmute(control.vtbl_fn(0));
                let mut ctrl2_ptr: *mut c_void = null_mut();
                if qi(control.as_ptr(), &IID_IAUDIO_SESSION_CONTROL2, &mut ctrl2_ptr) != S_OK
                    || ctrl2_ptr.is_null() { continue; }
                let control2 = ComPtr(ctrl2_ptr);
                // IAudioSessionControl2::GetProcessId（vtable 14）
                let get_pid: unsafe extern "system" fn(*mut c_void, *mut u32) -> HResult =
                    std::mem::transmute(control2.vtbl_fn(14));
                let mut pid: u32 = 0;
                if get_pid(control2.as_ptr(), &mut pid) != S_OK || !own.contains(&pid) {
                    continue;
                }
                matched += 1;
                last_pid = pid;
                last_exe = map
                    .get(&pid)
                    .map(|(_, name)| name.clone())
                    .unwrap_or_default();

                // 核對先行，唔啱先修（v1.0.22）：v1.0.19 改成每個
                // 階段只設一次，結果用戶截圖仍然顯示 WebView2——
                // Chromium 開新音訊串流（切歌／暫停再播／切裝置）
                // 會將工作階段名、圖示、分組覆寫返做 WebView2，
                // 階段 instance id 唔變，只設一次就永遠修唔返。
                // 而家每輪讀返現值（GetDisplayName 4 / GetIconPath
                // 6 / GetGroupingParam 8），同目標唔同先 Set——
                // 冇被覆寫嗰陣零寫入，混音程式唔會不停刷新；
                // 被覆寫就即刻修返，唔會再變嚟變去俾用戶睇到。
                let cur_name = session_string(&control, 4);
                let cur_icon = session_string(&control, 6);
                let get_group: unsafe extern "system" fn(*mut c_void, *mut Guid) -> HResult =
                    std::mem::transmute(control.vtbl_fn(8));
                let mut cur_group = Guid {
                    data1: 0, data2: 0, data3: 0, data4: [0; 8],
                };
                let hr_get_group = get_group(control.as_ptr(), &mut cur_group);
                let group_ok = hr_get_group == S_OK
                    && cur_group.data1 == SESSION_GROUPING_GUID.data1
                    && cur_group.data2 == SESSION_GROUPING_GUID.data2
                    && cur_group.data3 == SESSION_GROUPING_GUID.data3
                    && cur_group.data4 == SESSION_GROUPING_GUID.data4;
                let name_ok = cur_name == "Music Player";
                let icon_ok = cur_icon.eq_ignore_ascii_case(&icon_path_text);
                let mut hrs: Vec<String> = Vec::new();
                if !group_ok || !name_ok || !icon_ok {
                    // SetGroupingParam（9）先行：全部自家階段同一
                    // 分組，混音程式合併做一項。SetDisplayName
                    // （5）/ SetIconPath（7）第二參數係事件
                    // context GUID 指標，NULL 即可。圖示固定指向
                    // 本程式 exe 第一個圖示資源。
                    let set_group: unsafe extern "system" fn(*mut c_void, *const Guid, *const Guid) -> HResult =
                        std::mem::transmute(control.vtbl_fn(9));
                    let set_name: unsafe extern "system" fn(*mut c_void, *const u16, *const Guid) -> HResult =
                        std::mem::transmute(control.vtbl_fn(5));
                    let set_icon: unsafe extern "system" fn(*mut c_void, *const u16, *const Guid) -> HResult =
                        std::mem::transmute(control.vtbl_fn(7));
                    if !group_ok {
                        let hr = set_group(control.as_ptr(), &SESSION_GROUPING_GUID, std::ptr::null());
                        hrs.push(format!("分組={:#010x}", hr as u32));
                    }
                    if !name_ok {
                        let hr = set_name(control.as_ptr(), display_name.as_ptr(), std::ptr::null());
                        hrs.push(format!("名稱={:#010x}（原「{}」）", hr as u32, cur_name));
                    }
                    if !icon_ok {
                        let hr = set_icon(control.as_ptr(), icon_path.as_ptr(), std::ptr::null());
                        hrs.push(format!("圖示={:#010x}（原「{}」）", hr as u32, cur_icon));
                    }
                    repaired_this_round += 1;
                    SESSION_REPAIRS.fetch_add(
                        1,
                        std::sync::atomic::Ordering::Relaxed,
                    );
                }
                last_hrs = if hrs.is_empty() {
                    "本輪無需修復".to_string()
                } else {
                    hrs.join("，")
                };
                // 讀返修復後嘅名，診斷行顯示真值唔估。
                last_name = session_string(&control, 4);
            }
        }
        let repairs = SESSION_REPAIRS.load(std::sync::atomic::Ordering::Relaxed);
        if matched == 0 {
            set_session_diag(format!(
                "音量混音身份：未找到本程式工作階段（全部裝置共 {} 個階段，自家程序 {} 個；播歌後先會出現）。累計修復 {} 次。",
                total_sessions,
                own.len(),
                repairs
            ));
        } else {
            set_session_diag(format!(
                "音量混音身份：自家工作階段 {} 個（程序 {} {}），目前顯示名「{}」，{}；累計修復 {} 次（本輪 {} 個）。",
                matched,
                last_pid,
                last_exe,
                last_name,
                last_hrs,
                repairs,
                repaired_this_round
            ));
        }
        Ok(())
    }

}

/// 列出 Windows 目前連接緊嘅播放裝置（真名 + 預設標記）。
/// 非 Windows 回傳空清單，前端退返瀏覽器 enumerateDevices。
pub fn list_audio_devices() -> Result<Vec<AudioDevice>, String> {
    #[cfg(windows)]
    {
        win::list_render_devices()
    }
    #[cfg(not(windows))]
    {
        Ok(Vec::new())
    }
}

/// 將指定裝置設做 Windows 預設輸出（免咪高峰授權）。
/// 非 Windows 回錯誤，前端如實提示。
pub fn set_default_audio_device(device_id: &str) -> Result<String, String> {
    #[cfg(windows)]
    {
        win::set_default_render_device(device_id)
    }
    #[cfg(not(windows))]
    {
        let _ = device_id;
        Err("此平台不支援切換輸出裝置".to_string())
    }
}

/// 音量混音身份診斷文字（設定 → 診斷 → 音量混音診斷）。
/// 非 Windows 回空字串，前端唔顯示內容。
pub fn audio_session_diag() -> String {
    #[cfg(windows)]
    {
        win::session_diag()
    }
    #[cfg(not(windows))]
    {
        String::new()
    }
}

/// 設定本程序嘅 AppUserModelID（AUMID），同 tauri.conf.json
/// identifier 一致。Windows 11 音量混音程式同工作列以 AUMID
/// 認程式身份；唔設嘅話主程序同 WebView2 子程序身份分開，
/// 混音程式有機會將聲音歸去 WebView2 嗰邊。必須喺建立任何
/// 視窗／WebView2 之前叫（main 一開始），設定後唔可以再改。
/// 非 Windows 唔做嘢。
pub fn set_app_user_model_id() {
    #[cfg(windows)]
    {
        #[link(name = "shell32")]
        extern "system" {
            fn SetCurrentProcessExplicitAppUserModelID(app_id: *const u16) -> i32;
        }
        let wide: Vec<u16> = "com.musicplayer.app"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let _ = SetCurrentProcessExplicitAppUserModelID(wide.as_ptr());
        }
    }
}

/// 背景定期核對本程式（連 WebView2 子程序）嘅音訊工作階段
/// 身份：分組 GUID、顯示名 Music Player、exe 圖示。工作階段
/// 要播歌先出現；Chromium 開新串流會覆寫返做 WebView2，
/// 所以唔可以只設一次——每秒核對一次，讀返現值同目標唔同
/// 先修復，冇被覆寫嗰陣零寫入，混音程式唔會不停刷新，
/// 被覆寫就即刻修返，用戶唔會再見到 WebView2 名／通用圖示，
/// 亦唔會重複出幾項。非 Windows 唔做嘢。
pub fn start_audio_session_identity_thread(background: std::sync::Arc<std::sync::atomic::AtomicBool>) {
    #[cfg(windows)]
    {
        std::thread::spawn(move || loop {
            win::set_audio_session_identity();
            // 前景每秒核對（新串流覆寫即刻修返）；背景／最小化
            // 減到 5 秒一次，閒置收起唔好每秒行 COM 列舉。
            let secs = if background.load(std::sync::atomic::Ordering::Relaxed) { 5 } else { 1 };
            std::thread::sleep(std::time::Duration::from_secs(secs));
        });
    }
    #[cfg(not(windows))]
    let _ = background;
}
