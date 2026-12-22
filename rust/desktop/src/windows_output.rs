//! Keep the GPUI window at its original integrity level for Explorer drag and
//! drop. The sole elevated process is a session-scoped, write-only worker.
mod session;
mod transfer;

use anyhow::{Context, Result};
use futures_channel::oneshot;
use gpui_kit::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use session::Connection;
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{Arc, Mutex},
};
use windows::{
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND},
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize,
        },
        UI::Shell::{
            FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_NOTESTFILECREATE, FOS_OVERWRITEPROMPT,
            FOS_PATHMUSTEXIST, FileSaveDialog, IFileSaveDialog, IShellItem, IsUserAnAdmin,
            SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
        },
    },
    core::{HRESULT, HSTRING},
};
use xml_merge_core::{OutputWriter, StagedFile};

pub const WRITER_ARG: &str = "--xml-merge-writer";

pub struct Writer {
    hwnd: isize,
    connection: Mutex<Option<Connection>>,
}

impl Writer {
    pub fn for_window(window: &Window, interactive: bool) -> Option<Arc<dyn OutputWriter>> {
        if !interactive || is_admin() {
            return None;
        }
        Some(Arc::new(Self {
            hwnd: owner(window)?,
            connection: Mutex::default(),
        }))
    }
}

impl OutputWriter for Writer {
    fn active_for(&self, directory: &Path) -> bool {
        transfer::local_path(directory)
            && self
                .connection
                .lock()
                .is_ok_and(|c| c.as_ref().is_some_and(Connection::running))
    }

    fn publish(&self, files: &[StagedFile]) -> Result<()> {
        let plan = transfer::Plan::new(files)?;
        let mut session = self
            .connection
            .lock()
            .map_err(|_| anyhow::anyhow!("写入进程状态不可用"))?;
        let mut writer = match session.take() {
            Some(writer) if writer.running() => writer,
            _ => with_shell(|| Connection::launch(self.hwnd))?,
        };
        // A transport error drops this connection. Never replay a possibly
        // partially committed batch. A rejected file does not end the session.
        let reply = plan
            .send(&mut writer.pipe, files)
            .context("与管理员写入进程的连接中断")?;
        *session = Some(writer);
        reply.map_err(anyhow::Error::msg)
    }
}

pub fn run_writer(args: &[PathBuf]) -> ExitCode {
    let [_, parent, channel] = args else {
        return ExitCode::from(2);
    };
    if !is_admin() {
        return ExitCode::FAILURE;
    }
    match session::connect(parent, channel).and_then(transfer::serve) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn is_admin() -> bool {
    // SAFETY: reads the current token without changing it.
    unsafe { IsUserAnAdmin().as_bool() }
}

pub fn cancelled(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<windows::core::Error>()
        .is_some_and(|e| e.code() == HRESULT::from_win32(ERROR_CANCELLED.0))
}
fn owner(window: &Window) -> Option<isize> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

// Save dialogs and ShellExecuteEx run on background threads. Keep
// Shell interfaces on this STA and release them before CoUninitialize.
fn with_shell<T>(action: impl FnOnce() -> Result<T>) -> Result<T> {
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: every successful initialization, including S_FALSE, needs a matching call.
            unsafe { CoUninitialize() }
        }
    }
    // SAFETY: this is the worker thread and no apartment object escapes it.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    let _apartment = Apartment;
    action()
}

fn item(path: &Path) -> windows::core::Result<IShellItem> {
    // SAFETY: a temporary HSTRING owns the UTF-16 path for this synchronous call.
    unsafe { SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None) }
}

pub fn save_dialog(
    window: &Window,
    directory: &Path,
    suggested: &str,
) -> oneshot::Receiver<Result<Option<PathBuf>>> {
    let (tx, rx) = oneshot::channel();
    let hwnd = owner(window);
    let directory = directory.to_owned();
    let suggested = suggested.to_owned();
    std::thread::spawn(move || {
        let result = with_shell(|| {
            // SAFETY: the dialog and its results live only in this apartment.
            unsafe {
                let dialog: IFileSaveDialog =
                    CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
                // The default save dialog tests creation *before* returning a path,
                // so it would otherwise prevent our permission handling entirely.
                dialog.SetOptions(
                    dialog.GetOptions()?
                        | FOS_NOTESTFILECREATE
                        | FOS_OVERWRITEPROMPT
                        | FOS_PATHMUSTEXIST
                        | FOS_FORCEFILESYSTEM
                        | FOS_NOCHANGEDIR,
                )?;
                if let Ok(folder) = item(&directory) {
                    dialog.SetFolder(&folder)?;
                }
                dialog.SetFileName(&HSTRING::from(&suggested))?;
                if let Some(ext) = Path::new(&suggested).extension() {
                    dialog.SetDefaultExtension(&HSTRING::from(ext))?;
                }
                if let Err(error) = dialog.Show(hwnd.map(|raw| HWND(raw as _))) {
                    if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
                        return Ok(None);
                    }
                    return Err(error.into());
                }
                let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
                let path = OsString::from_wide(name.as_wide());
                CoTaskMemFree(Some(name.0.cast()));
                Ok(Some(PathBuf::from(path)))
            }
        });
        let _ = tx.send(result);
    });
    rx
}
#[cfg(test)]
#[test]
fn windows_cancellation_is_distinct_from_access_and_storage_errors() {
    for code in [1223, 5, 32, 112] {
        let error = anyhow::Error::new(windows::core::Error::from_hresult(HRESULT::from_win32(
            code,
        )))
        .context("ShellExecuteExW");
        assert_eq!(cancelled(&error), code == ERROR_CANCELLED.0);
    }
}
