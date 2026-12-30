use super::{Channel, HELPER, POLL};
use anyhow::{Context, Result, ensure};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io,
    mem::size_of,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr, thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_PIPE_CONNECTED, ERROR_PIPE_LISTENING, INVALID_HANDLE_VALUE, LocalFree,
        RPC_E_CHANGED_MODE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    NetworkManagement::{
        IpHelper::{ConvertInterfaceAliasToLuid, GetIfEntry2, MIB_IF_ROW2},
        Ndis::NET_LUID_LH,
    },
    Security::{
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
        SECURITY_ATTRIBUTES,
    },
    Storage::FileSystem::{
        CreateDirectoryW, FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX,
        SECURITY_IDENTIFICATION,
    },
    System::{
        Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize},
        Console::{AllocConsole, CTRL_BREAK_EVENT, GenerateConsoleCtrlEvent, GetConsoleWindow},
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId,
            GetNamedPipeServerProcessId, PIPE_NOWAIT, PIPE_REJECT_REMOTE_CLIENTS, PIPE_WAIT,
            SetNamedPipeHandleState,
        },
        SystemInformation::GetWindowsDirectoryW,
        Threading::{GetProcessId, WaitForSingleObject},
    },
    UI::{
        Shell::{
            IsUserAnAdmin, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
            ShellExecuteExW,
        },
        WindowsAndMessaging::{SW_HIDE, ShowWindow},
    },
};

fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain([0]).collect()
}

pub(super) struct Process(OwnedHandle);

impl Process {
    pub(super) fn id(&self) -> u32 {
        // SAFETY: self owns the handle returned by ShellExecuteExW.
        unsafe { GetProcessId(self.0.as_raw_handle()) }
    }

    pub(super) fn alive(&mut self) -> Result<bool> {
        // SAFETY: the live process handle is held throughout this call.
        match unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) } {
            WAIT_OBJECT_0 => Ok(false),
            WAIT_TIMEOUT => Ok(true),
            _ => Err(io::Error::last_os_error().into()),
        }
    }

    pub(super) fn wait(&mut self) {
        // SAFETY: the live process handle is held throughout this call.
        unsafe {
            WaitForSingleObject(self.0.as_raw_handle(), 6000);
        }
    }
}

fn pipe_name(id: u32) -> String {
    format!(r"\\.\pipe\RayKoi-TUN-{id}")
}

fn channel(pipe: File) -> Result<Channel> {
    Ok(Channel {
        input: Box::new(pipe.try_clone()?),
        output: Box::new(pipe),
    })
}

pub(super) fn launch() -> Result<(Process, Channel)> {
    let id = std::process::id();
    let name = wide(pipe_name(id));
    // SAFETY: valid local pipe name and a non-inheritable default security
    // descriptor. Never attach to an existing name. One local client only.
    let raw = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_REJECT_REMOTE_CLIENTS | PIPE_NOWAIT,
            1,
            65536,
            4096,
            0,
            ptr::null(),
        )
    };
    if raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error()).context("无法创建 TUN 本机管道");
    }
    // SAFETY: the API returned a new, valid, uniquely owned handle.
    let pipe = unsafe { File::from_raw_handle(raw) };
    let file = wide(std::env::current_exe()?);
    let parameters = wide(format!("{HELPER} {id}"));
    let verb = wide("runas");
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: parameters.as_ptr(),
        nShow: SW_HIDE,
        ..Default::default()
    };
    // SAFETY: initialize COM for the shell on this worker, pairing each
    // successful call (including S_FALSE) with CoUninitialize on this thread.
    let status = unsafe {
        CoInitializeEx(
            ptr::null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        )
    };
    ensure!(
        status >= 0 || status == RPC_E_CHANGED_MODE,
        "初始化 Windows Shell 失败"
    );
    // SAFETY: all pointer fields remain live and NUL-terminated until return.
    let launched = unsafe { ShellExecuteExW(&mut info) };
    let error = io::Error::last_os_error();
    if status >= 0 {
        unsafe {
            CoUninitialize();
        }
    }
    if launched == 0 {
        return Err(error).context("TUN 未取得管理员授权");
    }
    ensure!(!info.hProcess.is_null(), "未取得 TUN 进程句柄");
    // SAFETY: SEE_MASK_NOCLOSEPROCESS transfers ownership to this caller.
    let mut process = Process(unsafe { OwnedHandle::from_raw_handle(info.hProcess) });
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        // SAFETY: the pipe is synchronous, in non-blocking wait mode.
        if unsafe { ConnectNamedPipe(raw, ptr::null_mut()) } != 0 {
            break;
        }
        let err = io::Error::last_os_error();
        match err.raw_os_error().map(|n| n as u32) {
            Some(ERROR_PIPE_CONNECTED) => break,
            Some(ERROR_PIPE_LISTENING) => {
                ensure!(
                    process.alive()? && Instant::now() < deadline,
                    "TUN 辅助进程未响应"
                );
                thread::sleep(POLL);
            }
            _ => return Err(err.into()),
        }
    }
    let mut peer = 0;
    // SAFETY: verify the connected client against the process handle before
    // transmitting any secrets. Switch back to blocking byte-stream reads.
    ensure!(
        unsafe { GetNamedPipeClientProcessId(raw, &mut peer) } != 0
            && peer != 0
            && peer == process.id()
            && process.alive()?,
        "TUN 管道客户端身份不符"
    );
    if unsafe { SetNamedPipeHandleState(raw, &PIPE_WAIT, ptr::null(), ptr::null()) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok((process, channel(pipe)?))
}

pub(super) fn connect() -> Result<Channel> {
    // SAFETY: checks only the current process token.
    ensure!(unsafe { IsUserAnAdmin() } != 0, "需要管理员授权");
    let pid: u32 = std::env::args_os()
        .nth(2)
        .and_then(|id| id.to_str()?.parse().ok())
        .context("缺少调用进程 PID")?;
    ensure!(
        pid != 0 && std::env::args_os().len() == 3,
        "辅助进程参数无效"
    );
    let pipe = OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        // Never let an unelevated pipe server impersonate this client.
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(pipe_name(pid))?;
    let mut server = 0;
    // SAFETY: pipe owns a valid client handle; server is writable.
    ensure!(
        unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut server) } != 0
            && server == pid,
        "TUN 管道服务端身份不符"
    );
    channel(pipe)
}

pub(super) struct StagingDir(PathBuf);

impl StagingDir {
    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for StagingDir {
    fn drop(&mut self) {
        for core in [super::Core::Xray, super::Core::SingBox] {
            let _ = fs::remove_file(self.0.join(core.file()));
            for name in core.geo_files() {
                let _ = fs::remove_file(self.0.join(name));
            }
        }
        let _ = fs::remove_file(self.0.join("wintun.dll"));
        let _ = fs::remove_dir(&self.0);
    }
}

pub(super) fn staging_dir() -> Result<StagingDir> {
    // Avoid %TEMP% and other directories supplied by an unelevated caller.
    let mut buf = [0u16; 32768];
    // SAFETY: buf is writable and its capacity is given in UTF-16 units.
    let n = unsafe { GetWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    ensure!(n > 0 && n < buf.len(), "无法定位 Windows 目录");
    let base = PathBuf::from(OsString::from_wide(&buf[..n]));
    ensure!(base.is_absolute(), "Windows 目录无效");
    let path = base
        .join("Temp")
        .join(format!("raykoi-tun-{}", std::process::id()));
    // Do not inherit writable ACLs. Assign ownership to Administrators and
    // give SYSTEM and Administrators full access to the directory and files.
    let sddl = wide("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)");
    let mut descriptor = ptr::null_mut();
    // SAFETY: the SDDL is NUL-terminated and descriptor is writable. The
    // returned buffer belongs to us and is released below with LocalFree.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error().into());
    }
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    // SAFETY: both pointers remain valid for the synchronous call. Refuse
    // an existing path, including any pre-planted directory or reparse point.
    let created = unsafe { CreateDirectoryW(wide(&path).as_ptr(), &attributes) };
    let error = io::Error::last_os_error();
    unsafe {
        LocalFree(descriptor);
    }
    ensure!(created != 0, "无法创建受保护的 TUN 目录（{error}）");
    Ok(StagingDir(path))
}

fn luid(name: &str) -> Option<NET_LUID_LH> {
    let mut id = NET_LUID_LH::default();
    // SAFETY: name is NUL-terminated and id is writable.
    (unsafe { ConvertInterfaceAliasToLuid(wide(name).as_ptr(), &mut id) } == 0).then_some(id)
}

pub(super) fn prepare(name: &str) -> Result<()> {
    ensure!(luid(name).is_none(), "网卡已存在");
    // SAFETY: allocate a private console for the helper and child only.
    // The GUI remains unattached. This allows a graceful Ctrl-Break shutdown.
    unsafe {
        ensure!(AllocConsole() != 0, "无法创建 TUN 控制台");
        let window = GetConsoleWindow();
        if !window.is_null() {
            ShowWindow(window, SW_HIDE);
        }
    }
    Ok(())
}

pub(super) fn interrupt(pid: u32) {
    // SAFETY: Engine launched this child with CREATE_NEW_PROCESS_GROUP.
    unsafe {
        GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, pid);
    }
}

pub(super) fn totals(name: &str) -> Option<(u64, u64)> {
    let mut row = MIB_IF_ROW2 {
        InterfaceLuid: luid(name)?,
        ..Default::default()
    };
    // SAFETY: the LUID selects the adapter; the API fills a valid buffer.
    (unsafe { GetIfEntry2(&mut row) } == 0).then_some((row.OutOctets, row.InOctets))
}
