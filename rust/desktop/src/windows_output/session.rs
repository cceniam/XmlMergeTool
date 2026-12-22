//! Single-client, local connection. The ordinary UI owns the server end.
//! Neither side accepts a connection from an unrelated process.
use super::WRITER_ARG;
use anyhow::{Context, Result, ensure};
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    os::windows::{
        ffi::OsStringExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{ERROR_PIPE_CONNECTED, ERROR_PIPE_LISTENING, HANDLE, HWND, WAIT_TIMEOUT},
        Storage::FileSystem::{
            FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, SECURITY_ANONYMOUS,
        },
        System::{
            Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId,
                GetNamedPipeServerProcessId, PIPE_NOWAIT, PIPE_REJECT_REMOTE_CLIENTS, PIPE_WAIT,
                SetNamedPipeHandleState,
            },
            Threading::{
                GetProcessId, OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW, WaitForSingleObject,
            },
        },
        UI::Shell::{
            SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
        },
    },
    core::{GUID, HRESULT, HSTRING, PCWSTR, PWSTR, w},
};

pub(super) struct Connection {
    pub pipe: File,
    process: OwnedHandle,
}

fn pipe_name(id: &str) -> String {
    format!(r"\\.\pipe\XmlMergeTool-{id}")
}

impl Connection {
    pub fn running(&self) -> bool {
        // SAFETY: the process handle remains owned by this connection.
        unsafe { WaitForSingleObject(HANDLE(self.process.as_raw_handle()), 0) == WAIT_TIMEOUT }
    }

    pub fn launch(owner: isize) -> Result<Self> {
        let id = format!("{:032x}", u128::from(GUID::new()?));
        let name = HSTRING::from(pipe_name(&id));
        let exe = HSTRING::from(std::env::current_exe()?.as_os_str());
        // No path supplied by the user, script, shell command or XML is an argument.
        let args = HSTRING::from(format!("{WRITER_ARG} {} {id}", std::process::id()));
        // SAFETY: HSTRINGs outlive the calls. Each successful handle is
        // transferred to an owning Rust type exactly once.
        unsafe {
            let h = CreateNamedPipeW(
                &name,
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_REJECT_REMOTE_CLIENTS | PIPE_NOWAIT,
                1,
                65536,
                4096,
                0,
                None,
            );
            if h.is_invalid() {
                return Err(std::io::Error::last_os_error().into());
            }
            let pipe = File::from_raw_handle(h.0);
            let mut launch = SHELLEXECUTEINFOW {
                cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
                hwnd: HWND(owner as _),
                lpVerb: w!("runas"),
                lpFile: PCWSTR(exe.as_ptr()),
                lpParameters: PCWSTR(args.as_ptr()),
                ..Default::default()
            };
            ShellExecuteExW(&mut launch).context("无法请求 Windows 管理员权限")?;
            ensure!(!launch.hProcess.is_invalid(), "未获得管理员写入进程句柄");
            let process = OwnedHandle::from_raw_handle(launch.hProcess.0);
            let pid = GetProcessId(launch.hProcess);
            ensure!(pid != 0, "无法确认管理员写入进程");
            // The time limit starts after Windows has finished asking for consent.
            let start = Instant::now();
            loop {
                match ConnectNamedPipe(h, None) {
                    Err(e) if e.code() == HRESULT::from_win32(ERROR_PIPE_CONNECTED.0) => break,
                    Err(e) if e.code() != HRESULT::from_win32(ERROR_PIPE_LISTENING.0) => {
                        return Err(e.into());
                    }
                    _ => {}
                }
                ensure!(
                    WaitForSingleObject(launch.hProcess, 25) == WAIT_TIMEOUT,
                    "管理员写入进程已退出"
                );
                ensure!(
                    start.elapsed() < Duration::from_secs(30),
                    "连接管理员写入进程超时"
                );
            }
            let mut client = 0;
            GetNamedPipeClientProcessId(h, &mut client)?;
            ensure!(pid == client, "写入进程身份不匹配");
            SetNamedPipeHandleState(h, Some(&PIPE_WAIT), None, None)?;
            Ok(Self { pipe, process })
        }
    }
}

pub(super) fn connect(parent: &Path, channel: &Path) -> Result<File> {
    let pid = parent.to_str().context("无效的进程号")?.parse::<u32>()?;
    let id = channel.to_str().context("无效的会话号")?;
    ensure!(
        id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "无效的写入会话"
    );
    // The GUI must never be able to impersonate the elevated client.
    let pipe = OpenOptions::new()
        .read(true)
        .write(true)
        .security_qos_flags(SECURITY_ANONYMOUS.0)
        .open(pipe_name(id))?;
    // SAFETY: both handles stay open during inspection. The length passed to
    // QueryFullProcessImageNameW is measured in UTF-16 code units.
    unsafe {
        let mut server = 0;
        GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &mut server)?;
        ensure!(server == pid, "进程号不匹配");
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?;
        let _process = OwnedHandle::from_raw_handle(h.0);
        let mut image = vec![0u16; 32768];
        let mut length = image.len() as u32;
        QueryFullProcessImageNameW(
            h,
            PROCESS_NAME_FORMAT(0),
            PWSTR(image.as_mut_ptr()),
            &mut length,
        )?;
        let path = PathBuf::from(OsString::from_wide(&image[..length as usize]));
        ensure!(
            fs::canonicalize(path)? == fs::canonicalize(std::env::current_exe()?)?,
            "写入请求来自其他应用"
        );
    }
    Ok(pipe)
}
