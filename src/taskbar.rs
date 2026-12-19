use crate::{I18n, Player};
use slint::{
    ComponentHandle, Weak,
    winit_030::winit::{
        raw_window_handle::{HasWindowHandle, RawWindowHandle},
        window::Window,
    },
};
use std::cell::RefCell;
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    },
    UI::{
        Shell::{
            DefSubclassProc, ITaskbarList3, RemoveWindowSubclass, SetWindowSubclass, THB_FLAGS,
            THB_ICON, THB_TOOLTIP, THBF_DISABLED, THBF_ENABLED, THBN_CLICKED, THUMBBUTTON,
            TaskbarList,
        },
        WindowsAndMessaging::{
            CreateIconFromResourceEx, DestroyIcon, HICON, IMAGE_FLAGS, IsZoomed,
            RegisterWindowMessageW, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, WM_COMMAND,
            WM_DPICHANGED, WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE, WM_NCDESTROY,
        },
    },
};
use windows_core::{Result, w};

const ACTIONS: [&str; 4] = ["play", "stop", "home", "mute"];
const SUBCLASS_ID: usize = 1;
const DPI_SUBCLASS_ID: usize = 2;

#[derive(Clone, PartialEq, Eq)]
struct Playback {
    ready: bool,
    playing: bool,
    muted: bool,
    labels: [String; 4],
}

struct ComApartment;

impl Drop for ComApartment {
    fn drop(&mut self) {
        // The callback, COM object and apartment all belong to the UI thread.
        unsafe { CoUninitialize() };
    }
}

struct Taskbar {
    api: ITaskbarList3,
    _apartment: ComApartment,
    last: Option<Playback>,
}

impl Taskbar {
    fn new() -> Result<Self> {
        // Winit may already have initialized the STA. S_FALSE also needs a matching uninitialize.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let apartment = ComApartment;
            let api: ITaskbarList3 = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
            api.HrInit()?;
            Ok(Self {
                api,
                _apartment: apartment,
                last: None,
            })
        }
    }

    fn update(&mut self, hwnd: HWND, state: Playback, recreate: bool) -> Result<()> {
        if recreate {
            self.last = None;
        }
        if self.last.as_ref() == Some(&state) {
            return Ok(());
        }
        let icons = [
            Icon::new(if state.playing {
                Symbol::Pause
            } else {
                Symbol::Play
            })?,
            Icon::new(Symbol::Stop)?,
            Icon::new(Symbol::Home)?,
            Icon::new(if state.muted {
                Symbol::Muted
            } else {
                Symbol::Speaker
            })?,
        ];
        let buttons: [_; ACTIONS.len()] = std::array::from_fn(|index| {
            let mut button = THUMBBUTTON {
                dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
                iId: index as u32,
                hIcon: icons[index].0,
                dwFlags: if state.ready || index == 3 {
                    THBF_ENABLED
                } else {
                    THBF_DISABLED
                },
                ..Default::default()
            };
            for (slot, ch) in button
                .szTip
                .iter_mut()
                .zip(state.labels[index].encode_utf16())
            {
                *slot = ch;
            }
            button
        });
        // The Shell copies the icons during this call.
        unsafe {
            if self.last.is_some() {
                self.api.ThumbBarUpdateButtons(hwnd, &buttons)?;
            } else {
                self.api.ThumbBarAddButtons(hwnd, &buttons)?;
            }
        }
        self.last = Some(state);
        Ok(())
    }
}

struct Hook {
    ui: Weak<Player>,
    created_message: u32,
}

/// Keep settings above the main window even within the topmost group.
pub fn own_settings_window(owner: &Window, settings: &Window) {
    use windows::Win32::UI::WindowsAndMessaging::{GWLP_HWNDPARENT, SetWindowLongPtrW};
    let (Ok(owner), Ok(settings)) = (owner.window_handle(), settings.window_handle()) else {
        return;
    };
    let (RawWindowHandle::Win32(owner), RawWindowHandle::Win32(settings)) =
        (owner.as_raw(), settings.as_raw())
    else {
        return;
    };
    // SAFETY: Both live top-level windows belong to this UI thread. For a top-level
    // window GWLP_HWNDPARENT sets the owner, preserving independent input.
    unsafe {
        SetWindowLongPtrW(
            HWND(settings.hwnd.get() as _),
            GWLP_HWNDPARENT,
            owner.hwnd.get(),
        );
    }
}

pub fn install(ui: &Player, window: &Window) {
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let hwnd = HWND(handle.hwnd.get() as _);
    // TaskbarButtonCreated is posted for the main window, including after Explorer restarts.
    let created_message = unsafe { RegisterWindowMessageW(w!("TaskbarButtonCreated")) };
    if created_message == 0 {
        return;
    }
    let taskbar: RefCell<Option<Taskbar>> = RefCell::new(None);
    let weak = ui.as_weak();
    ui.on_refresh_taskbar(move |recreate| {
        let Some(ui) = weak.upgrade() else { return };
        let Ok(mut taskbar) = taskbar.try_borrow_mut() else {
            return;
        };
        if recreate && taskbar.is_none() {
            *taskbar = Taskbar::new().ok();
        }
        if let Some(taskbar) = taskbar.as_mut() {
            let g = ui.global::<I18n>();
            let playing = ui.get_playing();
            let muted = ui.get_muted();
            let labels = [
                if playing {
                    g.get_taskbar_pause().to_string()
                } else {
                    g.get_taskbar_play().to_string()
                },
                g.get_taskbar_stop().to_string(),
                g.get_taskbar_home().to_string(),
                if muted {
                    g.get_taskbar_unmute().to_string()
                } else {
                    g.get_taskbar_mute().to_string()
                },
            ];
            let _ = taskbar.update(
                hwnd,
                Playback {
                    ready: ui.get_ready(),
                    playing,
                    muted,
                    labels,
                },
                recreate,
            );
        }
    });
    let hook = Box::into_raw(Box::new(Hook {
        ui: ui.as_weak(),
        created_message,
    }));
    // The subclass owns the allocation until WM_NCDESTROY on this same thread.
    unsafe {
        if !SetWindowSubclass(hwnd, Some(window_proc), SUBCLASS_ID, hook as usize).as_bool() {
            drop(Box::from_raw(hook));
        }
    }
}

fn toolbar_action(message: u32, wparam: usize) -> Option<&'static str> {
    if message != WM_COMMAND || ((wparam >> 16) & 0xffff) as u32 != THBN_CLICKED {
        return None;
    }
    ACTIONS.get(wparam & 0xffff).copied()
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    let hook = data as *mut Hook;
    // The pointer is valid for the lifetime of the subclass. Never borrow Slint or call COM
    // while the native window procedure is dispatching the message.
    unsafe {
        if message == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(hwnd, Some(window_proc), SUBCLASS_ID);
            drop(Box::from_raw(hook));
        } else if message == (*hook).created_message {
            let _ = (*hook)
                .ui
                .upgrade_in_event_loop(|ui| ui.invoke_refresh_taskbar(true));
        } else if let Some(action) = toolbar_action(message, wparam.0) {
            let _ = (*hook)
                .ui
                .upgrade_in_event_loop(move |ui| ui.invoke_action(action.into()));
            return LRESULT(0);
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}

struct DpiFix {
    in_size_move: bool,
    depth: u32,
}

fn should_apply_suggested_rect(
    width: i32,
    height: i32,
    in_size_move: bool,
    maximized: bool,
) -> bool {
    width > 0 && height > 0 && (in_size_move || !maximized)
}

/// Work around winit 0.30.x's WM_DPICHANGED nudge loop pulling windows back to
/// the monitor boundary on mixed-DPI displays by applying Windows' suggested rect.
pub fn install_dpi_fix(window: &Window) {
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let hwnd = HWND(handle.hwnd.get() as _);
    let state = Box::into_raw(Box::new(DpiFix {
        in_size_move: false,
        depth: 0,
    }));
    unsafe {
        if !SetWindowSubclass(hwnd, Some(dpi_window_proc), DPI_SUBCLASS_ID, state as usize)
            .as_bool()
        {
            drop(Box::from_raw(state));
        }
    }
}

unsafe extern "system" fn dpi_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    let state = data as *mut DpiFix;
    unsafe {
        match message {
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(hwnd, Some(dpi_window_proc), DPI_SUBCLASS_ID);
                drop(Box::from_raw(state));
                DefSubclassProc(hwnd, message, wparam, lparam)
            }
            WM_ENTERSIZEMOVE => {
                (*state).in_size_move = true;
                DefSubclassProc(hwnd, message, wparam, lparam)
            }
            WM_EXITSIZEMOVE => {
                (*state).in_size_move = false;
                DefSubclassProc(hwnd, message, wparam, lparam)
            }
            WM_DPICHANGED => {
                if (*state).depth > 0 {
                    // Swallow nested WM_DPICHANGED triggered by winit's intermediate SetWindowPos.
                    return LRESULT(0);
                }
                let suggested = (lparam.0 != 0).then(|| *(lparam.0 as *const RECT));
                let apply = suggested.filter(|r| {
                    should_apply_suggested_rect(
                        r.right - r.left,
                        r.bottom - r.top,
                        (*state).in_size_move,
                        IsZoomed(hwnd).as_bool(),
                    )
                });
                (*state).depth += 1;
                let res = DefSubclassProc(hwnd, message, wparam, lparam);
                if let Some(rect) = apply {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        rect.left,
                        rect.top,
                        rect.right - rect.left,
                        rect.bottom - rect.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                (*state).depth -= 1;
                res
            }
            _ => DefSubclassProc(hwnd, message, wparam, lparam),
        }
    }
}

struct Icon(HICON);

impl Drop for Icon {
    fn drop(&mut self) {
        let _ = unsafe { DestroyIcon(self.0) };
    }
}

#[derive(Clone, Copy)]
enum Symbol {
    Play,
    Pause,
    Stop,
    Home,
    Speaker,
    Muted,
}

impl Symbol {
    fn filled(self, x: i32, y: i32) -> bool {
        let vertical = (3..=12).contains(&y);
        match self {
            Self::Play => x >= 4 && x <= 12 - (2 * y - 15).abs(),
            Self::Pause => vertical && ((4..=6).contains(&x) || (9..=11).contains(&x)),
            Self::Stop => (4..=11).contains(&x) && (4..=11).contains(&y),
            Self::Home => vertical && (x == 3 || (x <= 12 && x >= 5 + (2 * y - 15).abs())),
            Self::Speaker | Self::Muted => {
                let cone = (3..=7).contains(&x) && (2 * y - 15).abs() <= 2 * x - 3;
                let body = (2..=4).contains(&x) && (6..=9).contains(&y);
                let mark = if matches!(self, Self::Muted) {
                    (10..=13).contains(&x) && (y == x - 4 || y == 19 - x)
                } else {
                    (x == 10 && (6..=9).contains(&y)) || (x == 13 && (4..=11).contains(&y))
                };
                cone || body || mark
            }
        }
    }
}

impl Icon {
    fn new(symbol: Symbol) -> Result<Self> {
        // A 16×16 32-bit icon resource contains a DIB header, bottom-up BGRA pixels
        // and a DWORD-aligned 1-bit transparency mask.
        const SIZE: usize = 16;
        const HEADER: usize = 40;
        const MASK: usize = HEADER + SIZE * SIZE * 4;
        let mut resource = [0u8; MASK + SIZE * 4];
        resource[0..4].copy_from_slice(&(HEADER as u32).to_le_bytes());
        resource[4..8].copy_from_slice(&(SIZE as u32).to_le_bytes());
        resource[8..12].copy_from_slice(&(2 * SIZE as u32).to_le_bytes());
        resource[12..14].copy_from_slice(&1u16.to_le_bytes());
        resource[14..16].copy_from_slice(&32u16.to_le_bytes());
        for row in 0..SIZE {
            for col in 0..SIZE {
                let (x, y) = (col as i32, (SIZE - 1 - row) as i32);
                let offset = HEADER + (row * SIZE + col) * 4;
                if symbol.filled(x, y) {
                    resource[offset..offset + 4].copy_from_slice(&[245, 245, 245, 255]);
                } else if [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)]
                    .into_iter()
                    .any(|(x, y)| symbol.filled(x, y))
                {
                    resource[offset..offset + 4].copy_from_slice(&[25, 25, 25, 255]);
                } else {
                    resource[MASK + row * 4 + col / 8] |= 0x80 >> (col % 8);
                }
            }
        }
        unsafe {
            CreateIconFromResourceEx(
                &resource,
                true,
                0x00030000,
                SIZE as i32,
                SIZE as i32,
                IMAGE_FLAGS(0),
            )
        }
        .map(Self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_recognized_thumbnail_buttons_dispatch() {
        for (index, action) in ACTIONS.iter().enumerate() {
            assert_eq!(
                toolbar_action(WM_COMMAND, ((THBN_CLICKED as usize) << 16) | index),
                Some(*action)
            );
        }
        assert_eq!(toolbar_action(WM_COMMAND, 1), None);
        assert_eq!(
            toolbar_action(WM_COMMAND, ((THBN_CLICKED as usize) << 16) | 4),
            None
        );
    }

    #[test]
    fn suggested_dpi_rect_applies_during_drag_and_normal_moves_only() {
        assert!(should_apply_suggested_rect(1125, 288, true, false));
        assert!(should_apply_suggested_rect(1125, 288, true, true));
        assert!(should_apply_suggested_rect(900, 230, false, false));
        assert!(!should_apply_suggested_rect(900, 230, false, true));
        assert!(!should_apply_suggested_rect(0, 230, true, false));
        assert!(!should_apply_suggested_rect(900, -1, true, false));
    }

    #[test]
    fn native_icons_are_created_for_each_button_state() {
        for symbol in [
            Symbol::Play,
            Symbol::Pause,
            Symbol::Stop,
            Symbol::Home,
            Symbol::Speaker,
            Symbol::Muted,
        ] {
            assert!(Icon::new(symbol).is_ok());
        }
    }
}
