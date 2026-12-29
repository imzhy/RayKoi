//! Last-resort child cleanup if RayKoi exits without running destructors.
//! The owner must still kill and wait for its child on normal shutdown or if
//! guard installation fails. Never look up or terminate other Xray processes.

use std::process::{Child, Command};

/// Call before spawning an ordinary, unprivileged Xray executable. Linux ties
/// the signal to the *thread* that spawns the child, not the thread group.
/// Keep that worker alive for the entire session. Privileged exec (setuid or
/// file capabilities) can clear the setting, and descendants do not inherit it.
#[cfg(target_os = "linux")]
pub(crate) fn prepare(cmd: &mut Command) {
    use std::{io, os::unix::process::CommandExt};

    let parent = std::process::id() as libc::pid_t;
    // SAFETY: after fork and before exec we only issue Linux syscalls and
    // construct errno-only errors. No allocations, logging, or locks.
    unsafe {
        cmd.pre_exec(move || {
            let zero: libc::c_ulong = 0;
            if libc::prctl(
                libc::PR_SET_PDEATHSIG,
                libc::SIGKILL as libc::c_ulong,
                zero,
                zero,
                zero,
            ) == -1
            {
                return Err(io::Error::last_os_error());
            }
            // A parent already dead when prctl ran will not trigger the signal.
            if libc::getppid() != parent {
                return Err(io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn prepare(_: &mut Command) {}

#[cfg(not(windows))]
pub(crate) struct Guard;

#[cfg(not(windows))]
pub(crate) fn guard(_: &Child) -> anyhow::Result<Guard> {
    Ok(Guard)
}

/// Own the sole, non-inheritable handle to this child's unnamed job. Windows
/// terminates the job members when the last handle closes, including on crash.
#[cfg(windows)]
pub(crate) struct Guard {
    _job: std::os::windows::io::OwnedHandle,
}

/// Assign immediately after spawn, before sending any configuration. The job
/// cannot protect the interval before assignment. A restrictive outer job may
/// reject nesting; propagate that error so the caller reaps the child.
#[cfg(windows)]
pub(crate) fn guard(child: &Child) -> anyhow::Result<Guard> {
    use anyhow::Context;
    use std::{
        io,
        mem::size_of,
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        ptr,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };

    // SAFETY: null security attributes and name select a private unnamed job.
    let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error()).context("无法为 Xray 创建进程作业");
    }
    // SAFETY: CreateJobObjectW returned a new, valid, uniquely owned handle.
    let job = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: the information class matches the structure and byte count. The
    // structure and both handles outlive their respective synchronous calls.
    let configured = unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            ptr::from_ref(&limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    if configured == 0 {
        return Err(io::Error::last_os_error()).context("无法设置 Xray 退出回收策略");
    }
    // SAFETY: Child owns the live process handle. Assignment does not consume it.
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error()).context("无法将 Xray 绑定到客户端进程作业");
    }
    Ok(Guard { _job: job })
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn child_receives_sigkill_when_its_spawning_worker_exits() {
    use std::os::unix::process::ExitStatusExt;

    // The test process stays alive. Only the worker that spawned sleep exits.
    let mut child = std::thread::spawn(|| {
        let mut command = Command::new("/bin/sleep");
        prepare(&mut command);
        command.arg("3").spawn().unwrap()
    })
    .join()
    .unwrap();
    assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGKILL));
}
