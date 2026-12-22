//! Windows system tray icon, context menu and the global show/hide hotkey.

/// Shortcut text shown in settings; the tray registers Ctrl+Alt+R.
pub const HOTKEY_SHORTCUT: &str = "mod-alt-r";

#[derive(Clone, Copy, Debug)]
pub enum TrayAction {
    Toggle,
    Quit,
    HotkeyFailed,
    SystemShutdown,
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    use cpui::Waker;

    use super::TrayAction;

    type Hwnd = *mut c_void;
    type Hinstance = *mut c_void;
    type Hicon = *mut c_void;
    type Hmenu = *mut c_void;
    type Hbitmap = *mut c_void;
    type Hdc = *mut c_void;
    type WndProc = unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize;

    const WM_DESTROY: u32 = 0x0002;
    const WM_CLOSE: u32 = 0x0010;
    const WM_QUERYENDSESSION: u32 = 0x0011;
    const WM_ENDSESSION: u32 = 0x0016;
    const WM_NULL: u32 = 0x0000;
    const WM_HOTKEY: u32 = 0x0312;
    const WM_LBUTTONUP: u32 = 0x0202;
    const WM_LBUTTONDBLCLK: u32 = 0x0203;
    const WM_RBUTTONUP: u32 = 0x0205;
    const WM_APP_TRAY: u32 = 0x8001;
    const WM_APP_HOTKEY: u32 = 0x8002;

    const NIM_ADD: u32 = 0;
    const NIM_DELETE: u32 = 2;
    const NIF_MESSAGE: u32 = 1;
    const NIF_ICON: u32 = 2;
    const NIF_TIP: u32 = 4;

    const MOD_CONTROL: u32 = 0x0002;
    const MOD_ALT: u32 = 0x0001;
    const MOD_NOREPEAT: u32 = 0x4000;
    const HOTKEY_ID: i32 = 1;
    const HOTKEY_VK: u32 = 'R' as u32;

    const MF_STRING: u32 = 0;
    const MF_SEPARATOR: u32 = 0x0800;
    const TPM_RIGHTBUTTON: u32 = 0x0002;
    const TPM_RETURNCMD: u32 = 0x0100;
    const TPM_NONOTIFY: u32 = 0x0080;
    const MENU_TOGGLE: usize = 1;
    const MENU_QUIT: usize = 2;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct Msg {
        hwnd: Hwnd,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        pt: Point,
        private: u32,
    }

    #[repr(C)]
    struct WndClassExW {
        cb_size: u32,
        style: u32,
        wnd_proc: Option<WndProc>,
        cls_extra: i32,
        wnd_extra: i32,
        instance: Hinstance,
        icon: Hicon,
        cursor: Hicon,
        background: *mut c_void,
        menu_name: *const u16,
        class_name: *const u16,
        icon_sm: Hicon,
    }

    #[repr(C)]
    struct NotifyIconDataW {
        cb_size: u32,
        hwnd: Hwnd,
        id: u32,
        flags: u32,
        callback_message: u32,
        icon: Hicon,
        tip: [u16; 128],
        state: u32,
        state_mask: u32,
        info: [u16; 256],
        version: u32,
        info_title: [u16; 64],
        info_flags: u32,
        guid: [u32; 4],
        balloon_icon: Hicon,
    }

    #[repr(C)]
    struct IconInfo {
        f_icon: i32,
        x_hotspot: u32,
        y_hotspot: u32,
        mask: Hbitmap,
        color: Hbitmap,
    }

    #[repr(C)]
    struct BitmapInfoHeader {
        size: u32,
        width: i32,
        height: i32,
        planes: u16,
        bit_count: u16,
        compression: u32,
        size_image: u32,
        x_pels: i32,
        y_pels: i32,
        clr_used: u32,
        clr_important: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(name: *const u16) -> Hinstance;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn RegisterClassExW(class: *const WndClassExW) -> u16;
        fn CreateWindowExW(
            ex_style: u32,
            class_name: *const u16,
            window_name: *const u16,
            style: u32,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            parent: Hwnd,
            menu: Hmenu,
            instance: Hinstance,
            param: *mut c_void,
        ) -> Hwnd;
        fn DefWindowProcW(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn DestroyWindow(hwnd: Hwnd) -> i32;
        fn GetMessageW(msg: *mut Msg, hwnd: Hwnd, min: u32, max: u32) -> i32;
        fn TranslateMessage(msg: *const Msg) -> i32;
        fn DispatchMessageW(msg: *const Msg) -> isize;
        fn PostQuitMessage(code: i32);
        fn PostMessageW(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> i32;
        fn RegisterHotKey(hwnd: Hwnd, id: i32, modifiers: u32, vk: u32) -> i32;
        fn UnregisterHotKey(hwnd: Hwnd, id: i32) -> i32;
        fn RegisterWindowMessageW(name: *const u16) -> u32;
        fn CreatePopupMenu() -> Hmenu;
        fn AppendMenuW(menu: Hmenu, flags: u32, id: usize, item: *const u16) -> i32;
        fn TrackPopupMenu(
            menu: Hmenu,
            flags: u32,
            x: i32,
            y: i32,
            reserved: i32,
            hwnd: Hwnd,
            rect: *const c_void,
        ) -> i32;
        fn DestroyMenu(menu: Hmenu) -> i32;
        fn GetCursorPos(point: *mut Point) -> i32;
        fn SetForegroundWindow(hwnd: Hwnd) -> i32;
        fn CreateIconIndirect(info: *const IconInfo) -> Hicon;
        fn DestroyIcon(icon: Hicon) -> i32;
        fn GetDC(hwnd: Hwnd) -> Hdc;
        fn ReleaseDC(hwnd: Hwnd, hdc: Hdc) -> i32;
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn Shell_NotifyIconW(message: u32, data: *const NotifyIconDataW) -> i32;
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateDIBSection(
            hdc: Hdc,
            bmi: *const BitmapInfoHeader,
            usage: u32,
            bits: *mut *mut c_void,
            section: *mut c_void,
            offset: u32,
        ) -> Hbitmap;
        fn CreateBitmap(
            width: i32,
            height: i32,
            planes: u32,
            bpp: u32,
            bits: *const c_void,
        ) -> Hbitmap;
        fn DeleteObject(object: *mut c_void) -> i32;
    }

    struct State {
        tx: Sender<TrayAction>,
        waker: Arc<Mutex<Option<Waker>>>,
        icon: isize,
        taskbar_message: u32,
        ignore_click: bool,
    }

    static STATE: Mutex<Option<State>> = Mutex::new(None);

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn emit(action: TrayAction) {
        let (tx, waker) = {
            let guard = match STATE.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            match guard.as_ref() {
                Some(state) => (state.tx.clone(), state.waker.clone()),
                None => return,
            }
        };
        let _ = tx.send(action);
        if let Ok(slot) = waker.lock()
            && let Some(waker) = slot.as_ref()
        {
            waker.wake();
        }
    }

    fn notify_data(hwnd: Hwnd, icon: Hicon) -> NotifyIconDataW {
        let mut tip = [0u16; 128];
        for (i, ch) in "Rstar".encode_utf16().enumerate() {
            tip[i] = ch;
        }
        NotifyIconDataW {
            cb_size: size_of::<NotifyIconDataW>() as u32,
            hwnd,
            id: 1,
            flags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            callback_message: WM_APP_TRAY,
            icon,
            tip,
            state: 0,
            state_mask: 0,
            info: [0; 256],
            version: 0,
            info_title: [0; 64],
            info_flags: 0,
            guid: [0; 4],
            balloon_icon: null_mut(),
        }
    }

    unsafe fn create_tray_icon() -> Option<Hicon> {
        const SIZE: usize = 32;
        let rgba = crate::icon::app_icon_rgba(SIZE);
        if rgba.len() != SIZE * SIZE * 4 {
            return None;
        }
        let hdc = unsafe { GetDC(null_mut()) };
        let bmi = BitmapInfoHeader {
            size: size_of::<BitmapInfoHeader>() as u32,
            width: SIZE as i32,
            height: -(SIZE as i32),
            planes: 1,
            bit_count: 32,
            compression: 0,
            size_image: 0,
            x_pels: 0,
            y_pels: 0,
            clr_used: 0,
            clr_important: 0,
        };
        let mut bits: *mut c_void = null_mut();
        let color = unsafe { CreateDIBSection(hdc, &bmi, 0, &mut bits, null_mut(), 0) };
        if !hdc.is_null() {
            unsafe { ReleaseDC(null_mut(), hdc) };
        }
        if color.is_null() || bits.is_null() {
            return None;
        }
        let pixels = unsafe { std::slice::from_raw_parts_mut(bits as *mut u8, SIZE * SIZE * 4) };
        for i in 0..SIZE * SIZE {
            pixels[i * 4] = rgba[i * 4 + 2];
            pixels[i * 4 + 1] = rgba[i * 4 + 1];
            pixels[i * 4 + 2] = rgba[i * 4];
            pixels[i * 4 + 3] = rgba[i * 4 + 3];
        }
        let row_bytes = SIZE.div_ceil(16) * 2;
        let mut mask = vec![0u8; row_bytes * SIZE];
        for y in 0..SIZE {
            for x in 0..SIZE {
                if rgba[(y * SIZE + x) * 4 + 3] < 16 {
                    mask[y * row_bytes + x / 8] |= 0x80 >> (x % 8);
                }
            }
        }
        let mask_bmp =
            unsafe { CreateBitmap(SIZE as i32, SIZE as i32, 1, 1, mask.as_ptr() as *const c_void) };
        if mask_bmp.is_null() {
            unsafe { DeleteObject(color) };
            return None;
        }
        let info = IconInfo {
            f_icon: 1,
            x_hotspot: 0,
            y_hotspot: 0,
            mask: mask_bmp,
            color,
        };
        let icon = unsafe { CreateIconIndirect(&info) };
        unsafe {
            DeleteObject(mask_bmp);
            DeleteObject(color);
        }
        if icon.is_null() { None } else { Some(icon) }
    }

    unsafe fn show_menu(hwnd: Hwnd) {
        let menu = unsafe { CreatePopupMenu() };
        if menu.is_null() {
            return;
        }
        let toggle_label = wide("显示/隐藏主窗口");
        let quit_label = wide("退出 Rstar");
        unsafe {
            AppendMenuW(menu, MF_STRING, MENU_TOGGLE, toggle_label.as_ptr());
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(menu, MF_STRING, MENU_QUIT, quit_label.as_ptr());
            let mut point = Point { x: 0, y: 0 };
            GetCursorPos(&mut point);
            SetForegroundWindow(hwnd);
            let command = TrackPopupMenu(
                menu,
                TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
                point.x,
                point.y,
                0,
                hwnd,
                null(),
            );
            PostMessageW(hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);
            match command as usize {
                MENU_TOGGLE => emit(TrayAction::Toggle),
                MENU_QUIT => emit(TrayAction::Quit),
                _ => {}
            }
        }
    }

    unsafe extern "system" fn wndproc(
        hwnd: Hwnd,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize {
        match msg {
            WM_APP_TRAY => {
                let event = (lparam as u32) & 0xFFFF;
                match event {
                    WM_LBUTTONUP => {
                        let mut ignore = false;
                        if let Ok(mut guard) = STATE.lock()
                            && let Some(state) = guard.as_mut()
                            && state.ignore_click
                        {
                            state.ignore_click = false;
                            ignore = true;
                        }
                        if !ignore {
                            emit(TrayAction::Toggle);
                        }
                    }
                    WM_LBUTTONDBLCLK => {
                        if let Ok(mut guard) = STATE.lock()
                            && let Some(state) = guard.as_mut()
                        {
                            state.ignore_click = true;
                        }
                    }
                    WM_RBUTTONUP => unsafe { show_menu(hwnd) },
                    _ => {}
                }
                0
            }
            WM_QUERYENDSESSION => 1,
            WM_ENDSESSION => {
                if wparam != 0 {
                    emit(TrayAction::SystemShutdown);
                }
                0
            }
            WM_HOTKEY => {
                emit(TrayAction::Toggle);
                0
            }
            WM_APP_HOTKEY => {
                let enable = wparam != 0;
                let ok = unsafe {
                    UnregisterHotKey(hwnd, HOTKEY_ID);
                    if enable {
                        RegisterHotKey(
                            hwnd,
                            HOTKEY_ID,
                            MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                            HOTKEY_VK,
                        ) != 0
                    } else {
                        true
                    }
                };
                if enable && !ok {
                    emit(TrayAction::HotkeyFailed);
                }
                0
            }
            WM_CLOSE => {
                unsafe { DestroyWindow(hwnd) };
                0
            }
            WM_DESTROY => {
                unsafe {
                    let nid = notify_data(hwnd, null_mut());
                    Shell_NotifyIconW(NIM_DELETE, &nid);
                    UnregisterHotKey(hwnd, HOTKEY_ID);
                }
                let guard = match STATE.lock() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                if let Some(state) = guard.as_ref() {
                    unsafe { DestroyIcon(state.icon as Hicon) };
                }
                drop(guard);
                if let Ok(mut guard) = STATE.lock() {
                    *guard = None;
                }
                unsafe { PostQuitMessage(0) };
                0
            }
            _ => {
                let (taskbar, icon) = {
                    let guard = match STATE.lock() {
                        Ok(guard) => guard,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    match guard.as_ref() {
                        Some(state) => (state.taskbar_message, state.icon as Hicon),
                        None => (0, null_mut()),
                    }
                };
                if taskbar != 0 && msg == taskbar {
                    unsafe {
                        let nid = notify_data(hwnd, icon);
                        Shell_NotifyIconW(NIM_ADD, &nid);
                    }
                    return 0;
                }
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
    }

    unsafe fn run(
        tx: Sender<TrayAction>,
        waker: Arc<Mutex<Option<Waker>>>,
        hwnd_slot: Arc<AtomicIsize>,
        ready: Sender<bool>,
        cancelled: Arc<AtomicBool>,
    ) {
        unsafe {
            let instance = GetModuleHandleW(null());
            let class_name = wide("RstarTrayHost");
            let class = WndClassExW {
                cb_size: size_of::<WndClassExW>() as u32,
                style: 0,
                wnd_proc: Some(wndproc),
                cls_extra: 0,
                wnd_extra: 0,
                instance,
                icon: null_mut(),
                cursor: null_mut(),
                background: null_mut(),
                menu_name: null(),
                class_name: class_name.as_ptr(),
                icon_sm: null_mut(),
            };
            let _ = RegisterClassExW(&class);
            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null_mut(),
            );
            if hwnd.is_null() {
                let _ = ready.send(false);
                return;
            }
            let taskbar_message = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
            let Some(icon) = create_tray_icon() else {
                DestroyWindow(hwnd);
                let _ = ready.send(false);
                return;
            };
            {
                let mut guard = match STATE.lock() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                *guard = Some(State {
                    tx,
                    waker,
                    icon: icon as isize,
                    taskbar_message,
                    ignore_click: false,
                });
            }
            let nid = notify_data(hwnd, icon);
            let _ = Shell_NotifyIconW(NIM_ADD, &nid);
            hwnd_slot.store(hwnd as isize, Ordering::SeqCst);
            let _ = ready.send(true);
            if cancelled.load(Ordering::SeqCst) {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
            let mut msg: Msg = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            hwnd_slot.store(0, Ordering::Relaxed);
        }
    }

    pub struct Tray {
        events: Receiver<TrayAction>,
        waker: Arc<Mutex<Option<Waker>>>,
        hwnd: Arc<AtomicIsize>,
        thread: Option<thread::JoinHandle<()>>,
    }

    impl Tray {
        pub fn spawn() -> Option<Tray> {
            let (tx, rx) = channel();
            let (ready_tx, ready_rx) = channel::<bool>();
            let waker = Arc::new(Mutex::new(None));
            let hwnd = Arc::new(AtomicIsize::new(0));
            let cancelled = Arc::new(AtomicBool::new(false));
            let thread_waker = waker.clone();
            let thread_hwnd = hwnd.clone();
            let thread_cancelled = cancelled.clone();
            let thread = thread::Builder::new()
                .stack_size(256 * 1024)
                .spawn(move || unsafe {
                    run(tx, thread_waker, thread_hwnd, ready_tx, thread_cancelled);
                })
                .ok()?;
            match ready_rx.recv_timeout(Duration::from_millis(1500)) {
                Ok(true) => Some(Tray {
                    events: rx,
                    waker,
                    hwnd,
                    thread: Some(thread),
                }),
                Ok(false) | Err(RecvTimeoutError::Disconnected) => {
                    let _ = thread.join();
                    None
                }
                Err(RecvTimeoutError::Timeout) => {
                    cancelled.store(true, Ordering::SeqCst);
                    let raw = hwnd.load(Ordering::SeqCst);
                    if raw != 0 {
                        unsafe { PostMessageW(raw as Hwnd, WM_CLOSE, 0, 0) };
                    }
                    None
                }
            }
        }

        pub fn set_waker(&self, waker: Waker) {
            if let Ok(mut guard) = self.waker.lock() {
                *guard = Some(waker);
            }
        }

        pub fn try_recv(&self) -> Option<TrayAction> {
            self.events.try_recv().ok()
        }

        pub fn set_hotkey(&self, enabled: bool) {
            let hwnd = self.hwnd.load(Ordering::Relaxed);
            if hwnd != 0 {
                unsafe {
                    PostMessageW(hwnd as Hwnd, WM_APP_HOTKEY, usize::from(enabled), 0);
                }
            }
        }
    }

    impl Drop for Tray {
        fn drop(&mut self) {
            let hwnd = self.hwnd.load(Ordering::Relaxed);
            if hwnd != 0 {
                unsafe {
                    PostMessageW(hwnd as Hwnd, WM_CLOSE, 0, 0);
                }
            }
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use cpui::Waker;

    use super::TrayAction;

    pub struct Tray;

    impl Tray {
        pub fn spawn() -> Option<Tray> {
            None
        }
        pub fn set_waker(&self, _waker: Waker) {}
        pub fn try_recv(&self) -> Option<TrayAction> {
            None
        }
        pub fn set_hotkey(&self, _enabled: bool) {}
    }
}

pub use imp::Tray;
