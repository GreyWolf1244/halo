//! Decide what kind of control has keyboard focus and how to insert into it,
//! from what Windows UI Automation reports. The Windows side fills
//! [`FocusInfo`]; everything here is pure so it can be tested anywhere.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FocusInfo {
    /// Process image name, e.g. "chrome.exe".
    pub exe: String,
    /// Foreground window title, e.g. "Untitled document - Google Docs - Google Chrome".
    pub window_title: String,
    pub window_class: String,
    /// UIA control type name: "Edit", "Document", "ComboBox", "Button", "Group", "Custom", "Pane"...
    pub control_type: String,
    pub name: String,
    pub automation_id: String,
    pub class_name: String,
    pub localized_type: String,
    /// ARIA role exposed by browsers ("searchbox", "textbox", "combobox").
    pub aria_role: String,
    /// Help text; Chromium exposes input placeholders here.
    pub help_text: String,
    pub framework_id: String,
    pub is_password: bool,
    /// False when UI Automation found no focused element at all.
    pub has_element: bool,
    /// Value pattern says read-only.
    pub read_only: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    /// A search box: no punctuation, lowercase-friendly.
    Search,
    /// Browser address bar (also treated like search).
    AddressBar,
    /// Google Docs/Sheets/Slides and other canvas or contenteditable editors: paste.
    RichEditor,
    /// A console/terminal window: type, never paste formatting.
    Terminal,
    /// An ordinary text field.
    Text,
    /// Password field: never insert.
    Password,
    /// Nothing editable has focus (desktop, a button...): copy to clipboard instead.
    NoTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InsertMethod {
    /// SendInput Unicode typing.
    Type,
    /// Clipboard + Ctrl+V, then restore the clipboard.
    Paste,
    /// Can't insert: leave the text on the clipboard.
    Clipboard,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub kind: FieldKind,
    pub method: InsertMethod,
    /// Friendly app name for history/badges: "Google Docs", "Chrome", "Discord".
    pub app: String,
    /// Stable key for per-app styles: "google-docs", "chrome", "discord".
    pub app_key: String,
    /// The browser hosting a web app, if any ("Chrome").
    pub host: Option<String>,
    /// Use Shift+Enter for line breaks (chat apps send on Enter).
    pub soft_newlines: bool,
}

const BROWSERS: &[(&str, &str)] = &[
    ("chrome", "Chrome"),
    ("msedge", "Edge"),
    ("firefox", "Firefox"),
    ("brave", "Brave"),
    ("opera", "Opera"),
    ("opera_gx", "Opera GX"),
    ("vivaldi", "Vivaldi"),
    ("arc", "Arc"),
    ("chromium", "Chromium"),
    ("librewolf", "LibreWolf"),
    ("zen", "Zen"),
];

const APPS: &[(&str, &str)] = &[
    ("discord", "Discord"),
    ("slack", "Slack"),
    ("teams", "Teams"),
    ("ms-teams", "Teams"),
    ("whatsapp", "WhatsApp"),
    ("telegram", "Telegram"),
    ("signal", "Signal"),
    ("notepad", "Notepad"),
    ("winword", "Word"),
    ("excel", "Excel"),
    ("powerpnt", "PowerPoint"),
    ("outlook", "Outlook"),
    ("olk", "Outlook"),
    ("onenote", "OneNote"),
    ("code", "VS Code"),
    ("cursor", "Cursor"),
    ("notion", "Notion"),
    ("obsidian", "Obsidian"),
    ("explorer", "File Explorer"),
    ("windowsterminal", "Terminal"),
    ("cmd", "Command Prompt"),
    ("powershell", "PowerShell"),
    ("pwsh", "PowerShell"),
    ("conhost", "Console"),
    ("vexcode", "VEXcode"),
    ("vexcode v5", "VEXcode"),
    ("searchhost", "Windows Search"),
    ("searchapp", "Windows Search"),
    ("startmenuexperiencehost", "Start"),
];

/// Web apps recognised from the browser window title ("... - Google Docs - Google Chrome").
const WEB_APPS: &[(&str, &str, &str, bool)] = &[
    // (title marker, friendly name, key, rich editor?)
    ("google docs", "Google Docs", "google-docs", true),
    ("google sheets", "Google Sheets", "google-sheets", true),
    ("google slides", "Google Slides", "google-slides", true),
    ("gmail", "Gmail", "gmail", true),
    ("notion", "Notion", "notion", true),
    ("microsoft word", "Word (web)", "word-web", true),
    ("word", "Word (web)", "word-web", false),
    ("discord", "Discord", "discord", true),
    ("slack", "Slack", "slack", true),
    ("chatgpt", "ChatGPT", "chatgpt", true),
    ("whatsapp", "WhatsApp", "whatsapp", true),
    ("youtube", "YouTube", "youtube", false),
    ("github", "GitHub", "github", false),
    ("canva", "Canva", "canva", true),
    ("overleaf", "Overleaf", "overleaf", true),
];

const CHAT_KEYS: &[&str] = &["discord", "slack", "teams", "whatsapp", "telegram", "signal", "chatgpt", "gmail"];

fn exe_stem(exe: &str) -> String {
    let base = exe.rsplit(['\\', '/']).next().unwrap_or(exe).to_lowercase();
    base.strip_suffix(".exe").unwrap_or(&base).to_string()
}

fn contains_ci(hay: &str, needle: &str) -> bool {
    hay.to_lowercase().contains(needle)
}

/// Is the focused element a search box? Looks at the ARIA role, the UIA
/// localized type, and name/automation id/placeholder containing "search".
pub fn is_search(f: &FocusInfo) -> bool {
    let editable = matches!(f.control_type.as_str(), "Edit" | "ComboBox" | "Document" | "Custom" | "Group" | "Text" | "");
    if !editable {
        return false;
    }
    let role = f.aria_role.to_lowercase();
    if role == "searchbox" || contains_ci(&f.localized_type, "search") {
        return true;
    }
    let fields = [&f.name, &f.automation_id, &f.help_text, &f.class_name];
    fields.iter().any(|s| {
        let l = s.to_lowercase();
        l.contains("search") || l.contains("zoeken") || l.contains("buscar") || l.contains("suche") || l.contains("rechercher") || l == "q"
    })
}

pub fn is_address_bar(f: &FocusInfo) -> bool {
    let id = f.automation_id.to_lowercase();
    let class = f.class_name.to_lowercase();
    let name = f.name.to_lowercase();
    class.contains("omniboxviewviews")
        || id == "urlbar-input"
        || id.contains("addressbar")
        || name.contains("address and search bar")
        || name.contains("search or enter address")
        || name.contains("search with google or enter address")
        || name.contains("search or enter web address")
}

/// Classify the focused element and pick how to insert.
pub fn classify(f: &FocusInfo, long_text: bool) -> Target {
    let stem = exe_stem(&f.exe);
    let browser = BROWSERS.iter().find(|(k, _)| *k == stem).map(|(_, n)| n.to_string());
    let title_l = f.window_title.to_lowercase();
    let web = if browser.is_some() {
        WEB_APPS.iter().find(|(m, _, _, _)| {
            // match " - Google Docs" style suffixes, or title starts with the app
            title_l.contains(&format!("- {m}")) || title_l.contains(&format!("| {m}")) || title_l.starts_with(m) || title_l.contains(&format!("{m} -"))
        })
    } else {
        None
    };
    let (app, app_key) = if let Some((_, n, k, _)) = web {
        (n.to_string(), k.to_string())
    } else if let Some(b) = &browser {
        (b.clone(), stem.clone())
    } else if let Some((_, n)) = APPS.iter().find(|(k, _)| *k == stem) {
        (n.to_string(), stem.clone())
    } else if stem.is_empty() {
        ("Unknown app".to_string(), "unknown".to_string())
    } else {
        let mut cs = stem.chars();
        let pretty = match cs.next() {
            Some(c) => c.to_uppercase().collect::<String>() + cs.as_str(),
            None => stem.clone(),
        };
        (pretty, stem.clone())
    };
    let soft_newlines = CHAT_KEYS.contains(&app_key.as_str());
    let mk = |kind: FieldKind, method: InsertMethod| Target {
        kind,
        method,
        app: app.clone(),
        app_key: app_key.clone(),
        host: if web.is_some() { browser.clone() } else { None },
        soft_newlines,
    };

    if f.is_password {
        return mk(FieldKind::Password, InsertMethod::Clipboard);
    }
    let wc = f.window_class.to_lowercase();
    if stem.is_empty() || wc == "progman" || wc == "workerw" || wc == "shell_traywnd" {
        return mk(FieldKind::NoTarget, InsertMethod::Clipboard);
    }
    let terminal = matches!(stem.as_str(), "windowsterminal" | "cmd" | "powershell" | "pwsh" | "conhost" | "wezterm-gui" | "alacritty" | "mintty")
        || wc == "consolewindowclass"
        || wc == "cascadia_hosting_window_class";
    if terminal {
        return mk(FieldKind::Terminal, InsertMethod::Type);
    }
    if f.has_element {
        let ct = f.control_type.as_str();
        let clearly_not_text = matches!(
            ct,
            "Button" | "CheckBox" | "RadioButton" | "Hyperlink" | "ListItem" | "TreeItem" | "MenuItem" | "TabItem" | "Image" | "Slider" | "ScrollBar" | "MenuBar" | "TitleBar" | "SplitButton" | "HeaderItem"
        );
        if clearly_not_text || (f.read_only && ct == "Edit") {
            return mk(FieldKind::NoTarget, InsertMethod::Clipboard);
        }
    }
    if browser.is_some() && is_address_bar(f) {
        return mk(FieldKind::AddressBar, InsertMethod::Type);
    }
    if is_search(f) {
        return mk(FieldKind::Search, InsertMethod::Type);
    }
    if let Some((_, _, _, rich)) = web {
        if *rich {
            return mk(FieldKind::RichEditor, InsertMethod::Paste);
        }
    }
    if browser.is_some() {
        // contenteditable regions show up as Document/Group/Custom with a textbox role.
        let ct = f.control_type.as_str();
        let role = f.aria_role.to_lowercase();
        if matches!(ct, "Document" | "Group" | "Custom" | "Pane") || role == "textbox" && ct != "Edit" {
            return mk(FieldKind::RichEditor, InsertMethod::Paste);
        }
    }
    if matches!(stem.as_str(), "winword" | "onenote" | "notion" | "obsidian" | "code" | "cursor" | "discord" | "slack" | "ms-teams" | "teams") {
        return mk(FieldKind::RichEditor, InsertMethod::Paste);
    }
    mk(FieldKind::Text, if long_text { InsertMethod::Paste } else { InsertMethod::Type })
}

/// Long text pastes instead of typing (typing 2,000 characters takes a while).
pub const LONG_TEXT_CHARS: usize = 240;

#[cfg(test)]
mod tests {
    use super::*;

    fn fi(exe: &str, title: &str, ct: &str) -> FocusInfo {
        FocusInfo { exe: exe.into(), window_title: title.into(), control_type: ct.into(), has_element: true, ..Default::default() }
    }

    #[test]
    fn google_docs_pastes() {
        let t = classify(&fi("C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe", "Robot notes - Google Docs - Google Chrome", "Document"), false);
        assert_eq!((t.kind, t.method, t.app.as_str(), t.host.as_deref()), (FieldKind::RichEditor, InsertMethod::Paste, "Google Docs", Some("Chrome")));
        // Docs' hidden input is an Edit inside an iframe; still paste.
        let t = classify(&fi("msedge.exe", "Essay - Google Docs - Work - Microsoft\u{200b} Edge", "Edit"), false);
        assert_eq!(t.method, InsertMethod::Paste);
    }

    #[test]
    fn search_boxes() {
        let mut f = fi("chrome.exe", "YouTube - Google Chrome", "Edit");
        f.aria_role = "combobox".into();
        f.name = "Search".into();
        assert_eq!(classify(&f, false).kind, FieldKind::Search);
        let mut f = fi("chrome.exe", "New Tab - Google Chrome", "Edit");
        f.class_name = "OmniboxViewViews".into();
        f.name = "Address and search bar".into();
        assert_eq!(classify(&f, false).kind, FieldKind::AddressBar);
        let mut f = fi("firefox.exe", "Mozilla Firefox", "Edit");
        f.automation_id = "urlbar-input".into();
        assert_eq!(classify(&f, false).kind, FieldKind::AddressBar);
        let mut f = fi("explorer.exe", "Downloads", "Edit");
        f.localized_type = "search box".into();
        assert_eq!(classify(&f, false).kind, FieldKind::Search);
        let mut f = fi("chrome.exe", "Amazon.com - Google Chrome", "Edit");
        f.help_text = "Search Amazon".into();
        assert_eq!(classify(&f, false).kind, FieldKind::Search);
    }

    #[test]
    fn normal_and_no_target() {
        let t = classify(&fi("notepad.exe", "Untitled - Notepad", "Document"), false);
        assert_eq!((t.kind, t.method, t.app.as_str()), (FieldKind::Text, InsertMethod::Type, "Notepad"));
        let t = classify(&fi("notepad.exe", "Untitled - Notepad", "Document"), true);
        assert_eq!(t.method, InsertMethod::Paste);
        let t = classify(&fi("explorer.exe", "", "Button"), false);
        assert_eq!(t.kind, FieldKind::NoTarget);
        let mut f = fi("explorer.exe", "", "List");
        f.window_class = "Progman".into();
        assert_eq!(classify(&f, false).kind, FieldKind::NoTarget);
        let mut f = fi("chrome.exe", "Sign in - Google Chrome", "Edit");
        f.is_password = true;
        assert_eq!(classify(&f, false).kind, FieldKind::Password);
        let t = classify(&fi("Discord.exe", "#general | Ridge - Discord", "Document"), false);
        assert_eq!((t.app.as_str(), t.soft_newlines), ("Discord", true));
        let t = classify(&fi("WindowsTerminal.exe", "PowerShell", "Text"), false);
        assert_eq!(t.kind, FieldKind::Terminal);
        let t = classify(&fi("mygame.exe", "Game", ""), false);
        assert_eq!((t.app.as_str(), t.app_key.as_str()), ("Mygame", "mygame"));
    }
}
