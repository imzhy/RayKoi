//! Own the notification icon on a separate Win32 message pump. The hidden
//! top-level window receives TaskbarCreated when Explorer restarts.
use super::{Action, SIDE, icon, title};
use anyhow::{Context, Result, ensure};
use async_channel::Sender;
use std::{
    cell::Cell,
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    w,
};

const CALLBACK: u32 = WM_APP + 44;
const UPDATE: u32 = WM_APP + 45;

pub struct Tray {
    window: usize,
    online: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Tray {
    pub fn new(events: Sender<Action>) -> Result<Self> {
        let (started, status) = mpsc::sync_channel(0);
        let online = Arc::new(AtomicBool::new(false));
        let worker_online = online.clone();
        let worker = thread::Builder::new()
            .name("raykoi-tray".into())
            .spawn(move || {
                let state = State {
                    events,
                    online: worker_online,
                    running: Cell::new(false),
                    // SAFETY: static, NUL-terminated message name.
                    recreated: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
                };
                state.run(started);
            })?;
        let window = status
            .recv_timeout(Duration::from_secs(3))
            .context("创建系统托盘超时")?;
        ensure!(window != 0, "无法创建 Windows 系统托盘");
        Ok(Self {
            window,
            online,
            worker: Some(worker),
        })
    }

    pub fn available(&self) -> bool {
        self.online.load(Ordering::Acquire)
    }

    pub fn set_running(&self, running: bool) {
        // SAFETY: no pointers are passed in messages across threads.
        unsafe {
            PostMessageW(self.window as HWND, UPDATE, running as usize, 0);
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        // WM_CLOSE also releases a popup menu if it is currently tracking.
        // SAFETY: the worker owns the window until its message loop exits.
        if let Some(worker) = self.worker.take()
            && !worker.is_finished()
            && unsafe { PostMessageW(self.window as HWND, WM_CLOSE, 0, 0) } != 0
        {
            let _ = worker.join();
        }
    }
}

struct State {
    events: Sender<Action>,
    online: Arc<AtomicBool>,
    running: Cell<bool>,
    recreated: u32,
}

impl State {
    fn run(&self, started: mpsc::SyncSender<usize>) {
        // SAFETY: this thread owns the class and window. GWLP_USERDATA is a
        // shared borrow of self for this invocation only. Clear it before
        // window destruction. Win32 can reenter the callback while tracking
        // a popup, hence the shared borrow and Cell instead of &mut State.
        unsafe {
            let class = WNDCLASSW {
                hInstance: GetModuleHandleW(null()),
                lpszClassName: w!("RayKoiTrayWindow"),
                lpfnWndProc: Some(window_proc),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                let _ = started.send(0);
                return;
            }
            let window = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class.lpszClassName,
                w!("RayKoi Tray"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                class.hInstance,
                null(),
            );
            if !window.is_null() {
                SetWindowLongPtrW(window, GWLP_USERDATA, std::ptr::from_ref(self) as isize);
                let ok = self.notify(window, NIM_ADD);
                self.online.store(ok, Ordering::Release);
                if started.send(if ok { window as usize } else { 0 }).is_ok() && ok {
                    let mut message = MSG::default();
                    while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                        TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
                self.online.store(false, Ordering::Release);
                self.notify(window, NIM_DELETE);
                SetWindowLongPtrW(window, GWLP_USERDATA, 0);
                DestroyWindow(window);
            } else {
                let _ = started.send(0);
            }
            UnregisterClassW(class.lpszClassName, class.hInstance);
        }
    }

    fn notify(&self, window: HWND, operation: NOTIFY_ICON_MESSAGE) -> bool {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: window,
            uID: 1,
            ..Default::default()
        };
        // SAFETY: all resources remain valid through the synchronous shell
        // call. Explorer takes its own copy of the icon.
        unsafe {
            if operation == NIM_DELETE {
                return Shell_NotifyIconW(operation, &data) != 0;
            }
            let mut pixels = icon(self.running.get());
            let mut mask = [0u8; SIDE * SIDE / 8];
            for (i, argb) in pixels.chunks_exact_mut(4).enumerate() {
                if argb[0] == 0 {
                    mask[i / 8] |= 0x80 >> (i % 8);
                }
                argb.reverse(); // ARGB -> BGRA
            }
            data.hIcon = CreateIcon(
                GetModuleHandleW(null()),
                SIDE as i32,
                SIDE as i32,
                1,
                32,
                mask.as_ptr(),
                pixels.as_ptr(),
            );
            if data.hIcon.is_null() {
                return false;
            }
            data.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE;
            data.uCallbackMessage = CALLBACK;
            for (slot, ch) in data
                .szTip
                .iter_mut()
                .zip(title(self.running.get()).encode_utf16())
            {
                *slot = ch;
            }
            let ok = Shell_NotifyIconW(operation, &data) != 0;
            DestroyIcon(data.hIcon);
            ok
        }
    }

    fn menu(&self, window: HWND) -> Option<Action> {
        let disabled = |condition| if condition { MF_GRAYED } else { MF_ENABLED };
        let running = self.running.get();
        // SAFETY: local menu, static labels, valid owning window. Returning the
        // command ID avoids sending untrusted window messages to the app.
        unsafe {
            let mut point = POINT::default();
            if GetCursorPos(&mut point) == 0 {
                return None;
            }
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return Some(Action::Show);
            }
            AppendMenuW(
                menu,
                MF_STRING,
                1,
                if super::english() {
                    w!("Show RayKoi")
                } else {
                    w!("打开 RayKoi")
                },
            );
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(
                menu,
                disabled(running),
                2,
                if super::english() {
                    w!("Start proxy")
                } else {
                    w!("启动代理")
                },
            );
            AppendMenuW(
                menu,
                disabled(!running),
                3,
                if super::english() {
                    w!("Stop proxy")
                } else {
                    w!("停止代理")
                },
            );
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(
                menu,
                MF_STRING,
                4,
                if super::english() {
                    w!("Quit RayKoi")
                } else {
                    w!("退出 RayKoi")
                },
            );
            SetForegroundWindow(window);
            let command = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                0,
                window,
                null(),
            );
            PostMessageW(window, WM_NULL, 0, 0);
            DestroyMenu(menu);
            match command {
                1 => Some(Action::Show),
                2 => Some(Action::Start),
                3 => Some(Action::Stop),
                4 => Some(Action::Quit),
                _ => None,
            }
        }
    }
}

unsafe extern "system" fn window_proc(window: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: only State::run installs a pointer on this window class. During
    // creation and destruction the default procedure handles all messages.
    unsafe {
        let ptr = GetWindowLongPtrW(window, GWLP_USERDATA) as *const State;
        let Some(state) = ptr.as_ref() else {
            return DefWindowProcW(window, msg, wp, lp);
        };
        let action = match msg {
            WM_CLOSE => {
                EndMenu();
                PostQuitMessage(0);
                None
            }
            CALLBACK if wp == 1 => match lp as u32 {
                WM_LBUTTONUP => Some(Action::Show),
                WM_RBUTTONUP | WM_CONTEXTMENU => state.menu(window),
                _ => None,
            },
            id if id == UPDATE || (id != 0 && id == state.recreated) => {
                if id == UPDATE {
                    state.running.set(wp != 0);
                }
                let online = (id == UPDATE && state.notify(window, NIM_MODIFY))
                    || state.notify(window, NIM_ADD);
                state.online.store(online, Ordering::Release);
                (!online).then_some(Action::Show)
            }
            _ => return DefWindowProcW(window, msg, wp, lp),
        };
        if let Some(action) = action {
            let _ = state.events.try_send(action);
        }
        0
    }
}
