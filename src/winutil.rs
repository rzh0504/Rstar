//! Small Win32 helpers: user registry values, WinINet refresh and autostart.

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::sync::OnceLock;

    type Hkey = isize;
    const HKEY_CURRENT_USER: Hkey = 0x8000_0001u32 as i32 as isize;
    const RRF_RT_REG_SZ: u32 = 0x0000_0002;
    const RRF_RT_REG_DWORD: u32 = 0x0000_0010;
    const REG_SZ: u32 = 1;
    const REG_DWORD: u32 = 4;
    const INTERNET_OPTION_SETTINGS_CHANGED: u32 = 39;
    const INTERNET_OPTION_REFRESH: u32 = 37;
    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const AUTOSTART_NAME: &str = "Rstar";

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegGetValueW(
            hkey: Hkey,
            subkey: *const u16,
            value: *const u16,
            flags: u32,
            kind: *mut u32,
            data: *mut c_void,
            size: *mut u32,
        ) -> i32;
        fn RegSetKeyValueW(
            hkey: Hkey,
            subkey: *const u16,
            value: *const u16,
            kind: u32,
            data: *const c_void,
            size: u32,
        ) -> i32;
        fn RegDeleteKeyValueW(hkey: Hkey, subkey: *const u16, value: *const u16) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn reg_get_u32(subkey: &str, name: &str) -> Option<u32> {
        let subkey = wide(subkey);
        let name = wide(name);
        let mut data: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&mut data as *mut u32) as *mut c_void,
                &mut size,
            )
        };
        (status == 0).then_some(data)
    }

    pub fn reg_set_u32(subkey: &str, name: &str, value: u32) -> Result<(), String> {
        let subkey = wide(subkey);
        let name = wide(name);
        let status = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                name.as_ptr(),
                REG_DWORD,
                (&value as *const u32) as *const c_void,
                std::mem::size_of::<u32>() as u32,
            )
        };
        if status == 0 {
            Ok(())
        } else {
            Err(format!("注册表写入失败（{status}）"))
        }
    }

    pub fn reg_get_str(subkey: &str, name: &str) -> Option<String> {
        let subkey = wide(subkey);
        let name = wide(name);
        let mut needed: u32 = 0;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut needed,
            )
        };
        if status != 0 && status != 234 {
            return None;
        }
        if needed == 0 {
            return Some(String::new());
        }
        let mut buf = vec![0u16; (needed as usize).div_ceil(2)];
        let mut size = (buf.len() * 2) as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr() as *mut c_void,
                &mut size,
            )
        };
        if status != 0 {
            return None;
        }
        let len = (size as usize / 2).min(buf.len());
        let slice = &buf[..len];
        let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
        Some(String::from_utf16_lossy(&slice[..end]))
    }

    pub fn reg_set_str(subkey: &str, name: &str, value: &str) -> Result<(), String> {
        let subkey = wide(subkey);
        let name = wide(name);
        let data = wide(value);
        let status = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                data.as_ptr() as *const c_void,
                (data.len() * 2) as u32,
            )
        };
        if status == 0 {
            Ok(())
        } else {
            Err(format!("注册表写入失败（{status}）"))
        }
    }

    pub fn reg_delete(subkey: &str, name: &str) -> Result<(), String> {
        let subkey = wide(subkey);
        let name = wide(name);
        let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, subkey.as_ptr(), name.as_ptr()) };
        if status == 0 || status == 2 {
            Ok(())
        } else {
            Err(format!("注册表删除失败（{status}）"))
        }
    }

    type InternetSetOptionWFn =
        unsafe extern "system" fn(*mut c_void, u32, *mut c_void, u32) -> i32;

    fn internet_set_option() -> Option<InternetSetOptionWFn> {
        static PROC: OnceLock<Option<InternetSetOptionWFn>> = OnceLock::new();
        *PROC.get_or_init(|| unsafe {
            let name = wide("wininet.dll");
            let module = LoadLibraryW(name.as_ptr());
            if module.is_null() {
                return None;
            }
            let proc = GetProcAddress(module, c"InternetSetOptionW".as_ptr().cast());
            if proc.is_null() {
                return None;
            }
            Some(std::mem::transmute::<*mut c_void, InternetSetOptionWFn>(proc))
        })
    }

    pub fn refresh_internet() {
        // Loaded on demand so the shell does not map WinINet until system proxy is used.
        let Some(set_option) = internet_set_option() else {
            return;
        };
        unsafe {
            set_option(
                std::ptr::null_mut(),
                INTERNET_OPTION_SETTINGS_CHANGED,
                std::ptr::null_mut(),
                0,
            );
            set_option(
                std::ptr::null_mut(),
                INTERNET_OPTION_REFRESH,
                std::ptr::null_mut(),
                0,
            );
        }
    }

    pub fn set_autostart(enabled: bool) -> Result<(), String> {
        if enabled {
            let exe = std::env::current_exe().map_err(|e| format!("无法获取程序路径：{e}"))?;
            let command = format!("\"{}\"", exe.display());
            reg_set_str(RUN_KEY, AUTOSTART_NAME, &command)
        } else {
            reg_delete(RUN_KEY, AUTOSTART_NAME)
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn reg_get_u32(_subkey: &str, _name: &str) -> Option<u32> {
        None
    }
    pub fn reg_set_u32(_subkey: &str, _name: &str, _value: u32) -> Result<(), String> {
        Err("仅支持 Windows".into())
    }
    pub fn reg_get_str(_subkey: &str, _name: &str) -> Option<String> {
        None
    }
    pub fn reg_set_str(_subkey: &str, _name: &str, _value: &str) -> Result<(), String> {
        Err("仅支持 Windows".into())
    }
    pub fn reg_delete(_subkey: &str, _name: &str) -> Result<(), String> {
        Err("仅支持 Windows".into())
    }
    pub fn refresh_internet() {}
    pub fn set_autostart(_enabled: bool) -> Result<(), String> {
        Err("仅支持 Windows".into())
    }
}

pub use imp::*;
