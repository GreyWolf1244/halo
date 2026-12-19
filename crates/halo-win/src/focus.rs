//! What has keyboard focus right now: the foreground window's process and
//! title, and the focused UI Automation element's type, name, automation id,
//! ARIA role and placeholder (help text).

use halo_core::field::FocusInfo;
use std::cell::RefCell;
use windows::core::{Interface, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationValuePattern, UIA_ValuePatternId};
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId};

thread_local! {
    static UIA: RefCell<Option<IUIAutomation>> = const { RefCell::new(None) };
}

pub fn foreground_window() -> isize {
    unsafe { GetForegroundWindow().0 as isize }
}

fn control_type_name(id: i32) -> &'static str {
    match id {
        50000 => "Button",
        50001 => "Calendar",
        50002 => "CheckBox",
        50003 => "ComboBox",
        50004 => "Edit",
        50005 => "Hyperlink",
        50006 => "Image",
        50007 => "ListItem",
        50008 => "List",
        50009 => "Menu",
        50010 => "MenuBar",
        50011 => "MenuItem",
        50012 => "ProgressBar",
        50013 => "RadioButton",
        50014 => "ScrollBar",
        50015 => "Slider",
        50016 => "Spinner",
        50017 => "StatusBar",
        50018 => "Tab",
        50019 => "TabItem",
        50020 => "Text",
        50021 => "ToolBar",
        50022 => "ToolTip",
        50023 => "Tree",
        50024 => "TreeItem",
        50025 => "Custom",
        50026 => "Group",
        50027 => "Thumb",
        50028 => "DataGrid",
        50029 => "DataItem",
        50030 => "Document",
        50031 => "SplitButton",
        50032 => "Window",
        50033 => "Pane",
        50034 => "Header",
        50035 => "HeaderItem",
        50036 => "Table",
        50037 => "TitleBar",
        50038 => "Separator",
        50039 => "SemanticZoom",
        50040 => "AppBar",
        _ => "",
    }
}

fn exe_of(hwnd: HWND) -> String {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return String::new();
        }
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        if !ok {
            return String::new();
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        path.rsplit('\\').next().unwrap_or(&path).to_string()
    }
}

fn window_text(hwnd: HWND) -> (String, String) {
    unsafe {
        let mut t = [0u16; 512];
        let n = GetWindowTextW(hwnd, &mut t);
        let mut c = [0u16; 256];
        let m = GetClassNameW(hwnd, &mut c);
        (String::from_utf16_lossy(&t[..n.max(0) as usize]), String::from_utf16_lossy(&c[..m.max(0) as usize]))
    }
}

fn uia() -> Option<IUIAutomation> {
    UIA.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                *slot = CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok();
            }
        }
        slot.clone()
    })
}

fn read_element(el: &IUIAutomationElement, f: &mut FocusInfo) {
    unsafe {
        f.has_element = true;
        if let Ok(id) = el.CurrentControlType() {
            f.control_type = control_type_name(id.0).to_string();
        }
        f.name = el.CurrentName().map(|b| b.to_string()).unwrap_or_default();
        f.automation_id = el.CurrentAutomationId().map(|b| b.to_string()).unwrap_or_default();
        f.class_name = el.CurrentClassName().map(|b| b.to_string()).unwrap_or_default();
        f.localized_type = el.CurrentLocalizedControlType().map(|b| b.to_string()).unwrap_or_default();
        f.aria_role = el.CurrentAriaRole().map(|b| b.to_string()).unwrap_or_default();
        f.help_text = el.CurrentHelpText().map(|b| b.to_string()).unwrap_or_default();
        f.framework_id = el.CurrentFrameworkId().map(|b| b.to_string()).unwrap_or_default();
        f.is_password = el.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(false);
        if let Ok(p) = el.GetCurrentPattern(UIA_ValuePatternId) {
            if let Ok(vp) = p.cast::<IUIAutomationValuePattern>() {
                f.read_only = vp.CurrentIsReadOnly().map(|b| b.as_bool()).unwrap_or(false);
            }
        }
    }
}

/// Snapshot of the focused control. Never fails: missing pieces stay empty.
pub fn focus_info() -> FocusInfo {
    let mut f = FocusInfo::default();
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return f;
        }
        f.exe = exe_of(hwnd);
        let (title, class) = window_text(hwnd);
        f.window_title = title;
        f.window_class = class;
    }
    if let Some(a) = uia() {
        unsafe {
            if let Ok(el) = a.GetFocusedElement() {
                read_element(&el, &mut f);
            }
        }
    }
    f
}
