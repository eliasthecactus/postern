//! Notices when the computer goes to sleep or its screen is locked.

#[cfg(target_os = "macos")]
mod system {
    use std::ptr::NonNull;

    use block2::RcBlock;
    use objc2_app_kit::{NSWorkspace, NSWorkspaceWillSleepNotification};
    use objc2_foundation::{NSDistributedNotificationCenter, NSNotification, NSString};

    /// Runs on the main thread, before the computer sleeps.
    pub fn watch(rests: impl Fn() + Clone + Send + Sync + 'static) {
        let block = |rests: Box<dyn Fn()>| RcBlock::new(move |_: NonNull<NSNotification>| rests());
        let sleeps = block(Box::new(rests.clone()));
        let locked = block(Box::new(rests));
        let name = NSString::from_str("com.apple.screenIsLocked");
        // The centers hold on to the observers, which stay for as long as the app runs.
        // SAFETY: the blocks take what the centers pass, and own everything they use.
        unsafe {
            let center = NSWorkspace::sharedWorkspace().notificationCenter();
            let sleep = NSWorkspaceWillSleepNotification;
            std::mem::forget(center.addObserverForName_object_queue_usingBlock(Some(sleep), None, None, &sleeps));
            let center = NSDistributedNotificationCenter::defaultCenter();
            std::mem::forget(center.addObserverForName_object_queue_usingBlock(Some(&name), None, None, &locked));
        }
    }
}

#[cfg(windows)]
mod system {
    use std::sync::OnceLock;

    use windows_sys::{
        Win32::{
            Foundation::{HWND, LPARAM, LRESULT, WPARAM},
            System::{
                LibraryLoader::GetModuleHandleW,
                RemoteDesktop::{NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification},
            },
            UI::WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, MSG, PBT_APMSUSPEND, RegisterClassW,
                WM_POWERBROADCAST, WM_WTSSESSION_CHANGE, WNDCLASSW, WTS_SESSION_LOCK,
            },
        },
        w,
    };

    static RESTS: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

    unsafe extern "system" fn hear(window: HWND, message: u32, what: WPARAM, more: LPARAM) -> LRESULT {
        let sleeps = message == WM_POWERBROADCAST && what == PBT_APMSUSPEND as WPARAM;
        let locked = message == WM_WTSSESSION_CHANGE && what == WTS_SESSION_LOCK as WPARAM;
        if (sleeps || locked)
            && let Some(rests) = RESTS.get()
        {
            rests();
        }
        // SAFETY: passes on what Windows gave us.
        unsafe { DefWindowProcW(window, message, what, more) }
    }

    /// Only windows hear about this, so there is one that nobody sees.
    pub fn watch(rests: impl Fn() + Clone + Send + Sync + 'static) {
        if RESTS.set(Box::new(rests)).is_err() {
            return;
        }
        std::thread::spawn(|| {
            // SAFETY: the class and its name live forever, and the window belongs to this thread.
            unsafe {
                let module = GetModuleHandleW(std::ptr::null());
                let name = w!("PosternRest");
                let class =
                    WNDCLASSW { lpfnWndProc: Some(hear), hInstance: module, lpszClassName: name, ..std::mem::zeroed() };
                RegisterClassW(&class);
                let none = std::ptr::null_mut();
                let window = CreateWindowExW(0, name, name, 0, 0, 0, 0, 0, none, none, module, std::ptr::null());
                if window.is_null() {
                    return;
                }
                WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION);
                let mut message: MSG = std::mem::zeroed();
                while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                    DispatchMessageW(&message);
                }
            }
        });
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod system {
    use futures_util::StreamExt;
    use zbus::{Connection, Proxy};

    /// Waits for a signal that says yes or no, for as long as the app runs.
    fn listen(system: bool, [service, path, interface, signal]: [&'static str; 4], rests: impl Fn() + Send + 'static) {
        let wait = async move || -> zbus::Result<()> {
            let bus = if system { Connection::system().await? } else { Connection::session().await? };
            let mut signals = Proxy::new(&bus, service, path, interface).await?.receive_signal(signal).await?;
            while let Some(message) = signals.next().await {
                if message.body().deserialize::<bool>().unwrap_or(false) {
                    rests();
                }
            }
            Ok(())
        };
        std::thread::spawn(move || zbus::block_on(wait()));
    }

    /// Desktops say it in different ways. Whoever is not there never says anything.
    pub fn watch(rests: impl Fn() + Clone + Send + Sync + 'static) {
        let manager = "org.freedesktop.login1.Manager";
        let sleep = ["org.freedesktop.login1", "/org/freedesktop/login1", manager, "PrepareForSleep"];
        listen(true, sleep, rests.clone());
        for (name, path) in [
            ("org.gnome.ScreenSaver", "/org/gnome/ScreenSaver"),
            ("org.freedesktop.ScreenSaver", "/org/freedesktop/ScreenSaver"),
            ("org.cinnamon.ScreenSaver", "/org/cinnamon/ScreenSaver"),
        ] {
            listen(false, [name, path, name, "ActiveChanged"], rests.clone());
        }
    }
}

pub use system::watch;
