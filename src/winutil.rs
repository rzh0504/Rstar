//! Small Win32 helpers: user registry values, WinINet refresh and autostart.

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;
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
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn QueryFullProcessImageNameW(
            process: *mut c_void,
            flags: u32,
            name: *mut u16,
            size: *mut u32,
        ) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn CreateJobObjectW(attrs: *const c_void, name: *const u16) -> *mut c_void;
        fn SetInformationJobObject(
            job: *mut c_void,
            class: u32,
            info: *const c_void,
            len: u32,
        ) -> i32;
        fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
    }

    const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: u32 = 9;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;

    #[repr(C)]
    #[derive(Default)]
    struct JobBasicLimitInformation {
        per_process_user_time_limit: i64,
        per_job_user_time_limit: i64,
        limit_flags: u32,
        minimum_working_set_size: usize,
        maximum_working_set_size: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct IoCounters {
        read_operation_count: u64,
        write_operation_count: u64,
        other_operation_count: u64,
        read_transfer_count: u64,
        write_transfer_count: u64,
        other_transfer_count: u64,
    }

    #[repr(C)]
    #[derive(Default)]
    struct JobExtendedLimitInformation {
        basic: JobBasicLimitInformation,
        io: IoCounters,
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory_used: usize,
        peak_job_memory_used: usize,
    }

    /// Kills the assigned child process when the handle closes, including on abrupt app exit.
    pub struct KillOnClose(isize);

    impl KillOnClose {
        pub fn new() -> Option<Self> {
            let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if job.is_null() {
                return None;
            }
            let info = JobExtendedLimitInformation {
                basic: JobBasicLimitInformation {
                    limit_flags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                    ..Default::default()
                },
                ..Default::default()
            };
            let ok = unsafe {
                SetInformationJobObject(
                    job,
                    JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                    (&info as *const JobExtendedLimitInformation).cast(),
                    std::mem::size_of::<JobExtendedLimitInformation>() as u32,
                )
            } != 0;
            if !ok {
                unsafe {
                    CloseHandle(job);
                }
                return None;
            }
            Some(KillOnClose(job as isize))
        }

        pub fn assign(&self, child: &Child) -> bool {
            unsafe { AssignProcessToJobObject(self.0 as *mut c_void, child.as_raw_handle()) != 0 }
        }
    }

    impl Drop for KillOnClose {
        fn drop(&mut self) {
            if self.0 != 0 {
                unsafe {
                    CloseHandle(self.0 as *mut c_void);
                }
            }
        }
    }

    #[link(name = "iphlpapi")]
    unsafe extern "system" {
        fn GetExtendedTcpTable(
            table: *mut c_void,
            size: *mut u32,
            order: i32,
            family: u32,
            class: u32,
            reserved: u32,
        ) -> u32;
    }

    #[repr(C)]
    struct TcpRowOwnerPid {
        state: u32,
        local_addr: u32,
        local_port: u32,
        remote_addr: u32,
        remote_port: u32,
        owning_pid: u32,
    }

    fn process_name(pid: u32) -> Option<String> {
        if pid == 0 {
            return None;
        }
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) } != 0;
        unsafe {
            CloseHandle(handle);
        }
        if !ok || len == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        let name = path.rsplit(['\\', '/']).next().unwrap_or(&path).to_string();
        (!name.is_empty()).then_some(name)
    }

    /// Returns the name of the process listening on `port`, if it can be determined.
    pub fn port_owner_name(port: u16) -> Option<String> {
        let pid = port_owner_pid(port)?;
        process_name(pid).or_else(|| Some(format!("PID {pid}")))
    }

    /// IPv4 listeners that can accept connections to 127.0.0.1.
    pub fn port_owner_pid(port: u16) -> Option<u32> {
        const AF_INET: u32 = 2;
        const TCP_TABLE_OWNER_PID_LISTENER: u32 = 3;
        let mut size: u32 = 0;
        unsafe {
            GetExtendedTcpTable(
                std::ptr::null_mut(),
                &mut size,
                0,
                AF_INET,
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            );
        }
        if size == 0 {
            return None;
        }
        let words = (size as usize).div_ceil(4) + 1;
        let mut buf = vec![0u32; words];
        let mut size = (buf.len() * 4) as u32;
        let status = unsafe {
            GetExtendedTcpTable(
                buf.as_mut_ptr() as *mut c_void,
                &mut size,
                0,
                AF_INET,
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        if status != 0 {
            return None;
        }
        let count = buf[0] as usize;
        let max = (buf.len() * 4 - 4) / std::mem::size_of::<TcpRowOwnerPid>();
        let count = count.min(max);
        let rows = unsafe { (buf.as_ptr().add(1)) as *const TcpRowOwnerPid };
        for i in 0..count {
            let row = unsafe { &*rows.add(i) };
            let local_port = u16::from_be((row.local_port & 0xFFFF) as u16);
            if local_port == port
                && matches!(row.local_addr.to_ne_bytes(), [0, 0, 0, 0] | [127, 0, 0, 1])
            {
                return Some(row.owning_pid);
            }
        }
        None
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

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: *mut c_void,
            op: *const u16,
            file: *const u16,
            params: *const u16,
            dir: *const u16,
            show: i32,
        ) -> *mut c_void;
    }

    pub fn open_url(url: &str) -> Result<(), String> {
        let op = wide("open");
        let file = wide(url);
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            )
        };
        if result as isize > 32 {
            Ok(())
        } else {
            Err(format!("无法打开链接（{}）", result as isize))
        }
    }

    pub fn open_dir(path: &std::path::Path) -> Result<(), String> {
        let _ = std::fs::create_dir_all(path);
        let op = wide("open");
        let file = wide(&path.to_string_lossy());
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            )
        };
        if result as isize > 32 {
            Ok(())
        } else {
            Err(format!("无法打开目录（{}）", result as isize))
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
    pub struct KillOnClose;

    impl KillOnClose {
        pub fn new() -> Option<Self> {
            None
        }
        pub fn assign(&self, _child: &std::process::Child) -> bool {
            false
        }
    }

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
    pub fn open_url(_url: &str) -> Result<(), String> {
        Err("仅支持 Windows".into())
    }
    pub fn open_dir(_path: &std::path::Path) -> Result<(), String> {
        Err("仅支持 Windows".into())
    }
    pub fn set_autostart(_enabled: bool) -> Result<(), String> {
        Err("仅支持 Windows".into())
    }
    pub fn port_owner_name(_port: u16) -> Option<String> {
        None
    }
}

pub use imp::*;

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    #[test]
    fn finds_owner_of_listening_port() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert_eq!(super::port_owner_pid(port), Some(std::process::id()));
        let owner = super::port_owner_name(port);
        assert!(owner.is_some(), "expected an owner process for port {port}");
    }

    #[cfg(windows)]
    #[test]
    fn job_object_kills_child_on_close() {
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};

        let job = super::KillOnClose::new().expect("create job object");
        let mut child = Command::new("cmd")
            .args(["/C", "ping", "-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        assert!(job.assign(&child));
        drop(job);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut exited = false;
        while Instant::now() < deadline {
            if child.try_wait().unwrap().is_some() {
                exited = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        if !exited {
            let _ = child.kill();
        }
        let _ = child.wait();
        assert!(exited, "child process survived job close");
    }
}
