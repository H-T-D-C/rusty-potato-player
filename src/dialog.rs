use slint::winit_030::{
    WinitWindowAccessor,
    winit::raw_window_handle::{HasWindowHandle, RawWindowHandle},
};
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::PathBuf,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Instant,
};
use windows::Win32::{
    Foundation::{ERROR_CANCELLED, HWND},
    System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
        CoInitializeEx, CoTaskMemFree, CoUninitialize,
    },
    UI::{
        Shell::{
            Common::COMDLG_FILTERSPEC, FDE_OVERWRITE_RESPONSE, FDE_SHAREVIOLATION_RESPONSE,
            FDEOR_DEFAULT, FDESVR_DEFAULT, FOS_DONTADDTORECENT, FOS_FORCEFILESYSTEM,
            FileOpenDialog, IFileDialog, IFileDialogEvents, IFileDialogEvents_Impl,
            IFileOpenDialog, IShellItem, SIGDN_FILESYSPATH,
        },
        WindowsAndMessaging::{MB_OK, MB_SETFOREGROUND, MessageBoxW},
    },
};
use windows_core::{ComObject, HSTRING, PCWSTR, Ref, Result, implement, w};

pub const AUDIO_EXTENSIONS: &[&str] = &["wav", "mp3", "flac", "ogg"];

pub struct Selection {
    pub path: PathBuf,
    pub confirmed: Option<Instant>,
    pub closed: Instant,
    pub ready: Instant,
}

fn owner(window: &slint::Window) -> Option<isize> {
    window.with_winit_window(|win| match win.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    })?
}

static ABOUT_OPEN: AtomicBool = AtomicBool::new(false);

pub fn about(window: &slint::Window) {
    if ABOUT_OPEN.swap(true, Ordering::AcqRel) {
        return;
    }
    let owner_hwnd = owner(window);
    if thread::Builder::new()
        .name("about".into())
        .spawn(move || {
            let text = HSTRING::from(concat!(
                "Rusty Potato Player ",
                env!("CARGO_PKG_VERSION"),
                "\nRust + Slint"
            ));
            unsafe {
                let _ = MessageBoxW(
                    owner_hwnd.map(|h| HWND(h as _)),
                    &text,
                    w!("Rusty Potato Player"),
                    MB_OK | MB_SETFOREGROUND,
                );
            }
            ABOUT_OPEN.store(false, Ordering::Release);
        })
        .is_err()
    {
        ABOUT_OPEN.store(false, Ordering::Release);
    }
}

pub fn pick(
    window: &slint::Window,
    filter_name: String,
    logging: bool,
    deliver: impl FnOnce(Result<Option<Selection>>) + Send + 'static,
) -> std::io::Result<()> {
    let hwnd = owner(window).ok_or_else(|| std::io::Error::other("Missing owner window"))?;
    thread::Builder::new()
        .name("picker".into())
        .spawn(move || {
            // All COM objects live on this thread. Publish before releasing the
            // dialog and uninitializing COM, which can block on shell cleanup.
            unsafe {
                if let Err(err) =
                    CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()
                {
                    deliver(Err(err));
                    return;
                }
                match CoCreateInstance::<_, IFileOpenDialog>(
                    &FileOpenDialog,
                    None,
                    CLSCTX_INPROC_SERVER,
                ) {
                    Ok(dialog) => deliver(select(&dialog, HWND(hwnd as _), &filter_name, logging)),
                    Err(err) => deliver(Err(err)),
                }
                CoUninitialize();
            }
        })?;
    Ok(())
}

fn select(
    dialog: &IFileOpenDialog,
    owner: HWND,
    filter_name: &str,
    logging: bool,
) -> Result<Option<Selection>> {
    let filter_label = HSTRING::from(filter_name);
    let filter = HSTRING::from(format!("*.{}", AUDIO_EXTENSIONS.join(";*.")));
    unsafe {
        dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
            pszName: PCWSTR(filter_label.as_ptr()),
            pszSpec: PCWSTR(filter.as_ptr()),
        }])?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_DONTADDTORECENT | FOS_FORCEFILESYSTEM)?;
        let events = logging.then(|| ComObject::new(Confirmation::default()));
        let cookie = events.as_ref().and_then(|events| {
            dialog
                .Advise(&events.to_interface::<IFileDialogEvents>())
                .ok()
        });
        let result = dialog.Show(Some(owner));
        let closed = Instant::now();
        if let Some(cookie) = cookie {
            let _ = dialog.Unadvise(cookie);
        }
        if let Err(err) = result {
            return if err.code() == ERROR_CANCELLED.to_hresult() {
                Ok(None)
            } else {
                Err(err)
            };
        }
        let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = OsString::from_wide(name.as_wide()).into();
        CoTaskMemFree(Some(name.0.cast()));
        Ok(Some(Selection {
            path,
            confirmed: events.and_then(|e| e.time.get().copied()),
            closed,
            ready: Instant::now(),
        }))
    }
}

// OnFileOk follows Windows validation. Only Show returning success commits a selection.
#[implement(IFileDialogEvents)]
#[derive(Default)]
struct Confirmation {
    time: OnceLock<Instant>,
}

impl IFileDialogEvents_Impl for Confirmation_Impl {
    fn OnFileOk(&self, _: Ref<IFileDialog>) -> Result<()> {
        let _ = self.time.set(Instant::now());
        Ok(())
    }
    fn OnFolderChanging(&self, _: Ref<IFileDialog>, _: Ref<IShellItem>) -> Result<()> {
        Ok(())
    }
    fn OnFolderChange(&self, _: Ref<IFileDialog>) -> Result<()> {
        Ok(())
    }
    fn OnSelectionChange(&self, _: Ref<IFileDialog>) -> Result<()> {
        Ok(())
    }
    fn OnTypeChange(&self, _: Ref<IFileDialog>) -> Result<()> {
        Ok(())
    }
    fn OnShareViolation(
        &self,
        _: Ref<IFileDialog>,
        _: Ref<IShellItem>,
    ) -> Result<FDE_SHAREVIOLATION_RESPONSE> {
        Ok(FDESVR_DEFAULT)
    }
    fn OnOverwrite(
        &self,
        _: Ref<IFileDialog>,
        _: Ref<IShellItem>,
    ) -> Result<FDE_OVERWRITE_RESPONSE> {
        Ok(FDEOR_DEFAULT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browsing_files_does_not_start_confirmation_timer() -> Result<()> {
        let events = ComObject::new(Confirmation::default());
        let listener = events.to_interface::<IFileDialogEvents>();
        // Our listener only records timestamps and never dereferences the dialog.
        unsafe {
            listener.OnFolderChange(None)?;
            listener.OnSelectionChange(None)?;
            assert!(events.time.get().is_none());
            let start = Instant::now();
            listener.OnFileOk(None)?;
            assert!(events.time.get().is_some_and(|time| *time >= start));
        }
        Ok(())
    }
}
