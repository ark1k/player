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
    const CLSID_POLICY_CONFIG_CLIENT: Guid = Guid {
        data1: 0x870A_F99C,
        data2: 0x171D,
        data3: 0x4F9E,
        data4: [0x90, 0x83, 0xF5, 0x37, 0x7E, 0x6A, 0x35, 0x55],
    };
    const IID_IPOLICY_CONFIG: Guid = Guid {
        data1: 0xF867_9F50,
        data2: 0x850A,
        data3: 0x41CF,
        data4: [0x9C, 0x72, 0x43, 0x0F, 0x29, 0x02, 0x90, 0xC8],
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

        let mut ptr: *mut c_void = null_mut();
        let hr = CoCreateInstance(
            &CLSID_POLICY_CONFIG_CLIENT,
            null_mut(),
            CLSCTX_ALL,
            &IID_IPOLICY_CONFIG,
            &mut ptr,
        );
        if hr != S_OK || ptr.is_null() {
            return Err(format!("無法建立裝置切換介面（HRESULT {:#010x}）", hr as u32));
        }
        let policy = ComPtr(ptr);
        let set_default: unsafe extern "system" fn(*mut c_void, *const u16, u32) -> HResult =
            std::mem::transmute(policy.vtbl_fn(13));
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
