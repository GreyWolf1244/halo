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
    // Linux process names
    ("google-chrome", "Chrome"),
    ("chromium-browser", "Chromium"),
    ("brave-browser", "Brave"),
    ("vivaldi-bin", "Vivaldi"),
    ("firefox-bin", "Firefox"),
    ("firefox-esr", "Firefox"),
    ("zen-bin", "Zen"),
    ("microsoft-edge", "Edge"),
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
    // Linux
    ("code-oss", "VS Code"),
    ("codium", "VSCodium"),
    ("kate", "Kate"),
    ("kwrite", "KWrite"),
    ("gedit", "Text Editor"),
    ("gnome-text-editor", "Text Editor"),
    ("soffice.bin", "LibreOffice"),
    ("libreoffice", "LibreOffice"),
    ("dolphin", "Dolphin"),
    ("nautilus", "Files"),
    ("konsole", "Konsole"),
    ("gnome-terminal-server", "Terminal"),
    ("kgx", "Console"),
    ("ptyxis", "Terminal"),
    ("kitty", "kitty"),
    ("alacritty", "Alacritty"),
    ("yakuake", "Yakuake"),
    ("xfce4-terminal", "Terminal"),
    ("thunderbird", "Thunderbird"),
    ("telegram-desktop", "Telegram"),
    ("signal-desktop", "Signal"),
    ("krunner", "KRunner"),
    ("plasmashell", "Plasma"),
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
        || LINUX_TERMINALS.contains(&stem.as_str())
        || f.control_type == "Terminal"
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
        let atspi_readonly = f.framework_id == "atspi" && f.read_only && matches!(ct, "Edit" | "Document") && web.is_none();
        if clearly_not_text || (f.read_only && ct == "Edit") || atspi_readonly {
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
    if matches!(stem.as_str(), "winword" | "onenote" | "notion" | "obsidian" | "code" | "code-oss" | "codium" | "cursor" | "discord" | "slack" | "ms-teams" | "teams" | "soffice.bin" | "libreoffice") {
        return mk(FieldKind::RichEditor, InsertMethod::Paste);
    }
    mk(FieldKind::Text, if long_text { InsertMethod::Paste } else { InsertMethod::Type })
}

const LINUX_TERMINALS: &[&str] = &[
    "konsole", "gnome-terminal-server", "kgx", "ptyxis", "kitty", "alacritty", "xterm", "uxterm", "tilix", "terminator", "foot", "yakuake", "xfce4-terminal",
    "guake", "lxterminal", "mate-terminal", "qterminal", "st", "urxvt", "rxvt", "terminology", "blackbox", "wezterm", "contour", "ghostty",
];

/// What AT-SPI (Linux accessibility) says about the focused element.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AtspiFocus {
    /// Role name as the app spells it: "entry" / "text box", "password text", "terminal", "document web"...
    pub role: String,
    /// Numeric AtspiRole (stable across toolkits); 0 when unknown.
    #[serde(default)]
    pub role_id: u32,
    pub name: String,
    /// Object attributes ("xml-roles", "placeholder-text", "id", "text-input-type"...).
    pub attrs: Vec<(String, String)>,
    /// AT-SPI state bitset (two u32 words).
    pub states: u64,
    /// Process name of the app ("firefox", "chrome", "konsole").
    pub exe: String,
    /// Application name when the process is unknown.
    pub app_name: String,
    /// Title of the window (frame) the element sits in.
    pub frame_title: String,
}

pub mod atspi_state {
    pub const EDITABLE: u32 = 7;
    pub const FOCUSED: u32 = 12;
    pub const MULTI_LINE: u32 = 17;
    pub const SINGLE_LINE: u32 = 26;
    pub const READ_ONLY: u32 = 43;
}

impl AtspiFocus {
    pub fn has(&self, state: u32) -> bool {
        state < 64 && self.states & (1u64 << state) != 0
    }
    pub fn attr(&self, k: &str) -> &str {
        self.attrs.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str()).unwrap_or("")
    }
}

/// Map AT-SPI's view onto the UI Automation-shaped [`FocusInfo`] that
/// [`classify`] understands.
pub fn from_atspi(a: &AtspiFocus) -> FocusInfo {
    use atspi_state::*;
    // Prefer the numeric role: toolkits disagree on names (GTK 4 says "text box").
    let by_id = match a.role_id {
        79 | 61 | 77 | 52 | 76 => "entry",
        40 => "password text",
        60 => "terminal",
        95 => "document web",
        94 => "document text",
        82 => "document frame",
        96 => "document email",
        92 => "document spreadsheet",
        93 => "document presentation",
        11 => "combo box",
        43 | 62 => "push button",
        7 => "check box",
        44 => "radio button",
        88 => "link",
        32 => "list item",
        91 | 56 => "tree item",
        35 => "menu item",
        37 => "page tab",
        27 => "image",
        51 => "slider",
        48 => "scroll bar",
        34 => "menu bar",
        23 | 69 | 39 | 20 | 49 | 68 => "frame",
        73 | 85 | 109 => "section",
        _ => "",
    };
    let role = if by_id.is_empty() { a.role.to_lowercase().replace('-', " ") } else { by_id.to_string() };
    let control_type = match role.as_str() {
        "entry" | "text box" | "textbox" | "search box" | "password text" | "text" | "spin button" | "editbar" | "autocomplete" => "Edit",
        "terminal" => "Terminal",
        "document web" | "document text" | "document frame" | "document email" | "document spreadsheet" | "document presentation" | "paragraph" | "section" | "article" => "Document",
        "combo box" => "ComboBox",
        "push button" | "toggle button" | "push button menu" => "Button",
        "check box" | "check menu item" => "CheckBox",
        "radio button" | "radio menu item" => "RadioButton",
        "link" => "Hyperlink",
        "list item" => "ListItem",
        "tree item" | "table cell" => "TreeItem",
        "menu item" => "MenuItem",
        "page tab" => "TabItem",
        "image" | "icon" => "Image",
        "slider" => "Slider",
        "scroll bar" => "ScrollBar",
        "menu bar" => "MenuBar",
        "frame" | "window" | "panel" | "filler" | "scroll pane" | "viewport" | "desktop frame" => "Pane",
        _ => "Custom",
    };
    let editable = a.has(EDITABLE);
    let textish = matches!(control_type, "Edit" | "Document");
    let exe = if a.exe.is_empty() { a.app_name.to_lowercase().replace(' ', "-") } else { a.exe.clone() };
    let search_input = a.attr("text-input-type").eq_ignore_ascii_case("search");
    FocusInfo {
        exe,
        window_title: a.frame_title.clone(),
        window_class: String::new(),
        control_type: control_type.to_string(),
        name: a.name.clone(),
        automation_id: a.attr("id").to_string(),
        class_name: a.attr("class").to_string(),
        localized_type: if search_input { "search box".into() } else { role.clone() },
        aria_role: a.attr("xml-roles").split_whitespace().next().unwrap_or("").to_string(),
        help_text: a.attr("placeholder-text").to_string(),
        framework_id: "atspi".into(),
        is_password: role == "password text",
        has_element: true,
        read_only: a.has(READ_ONLY) || (textish && !editable && control_type != "Terminal"),
    }
}

/// Long text pastes instead of typing (typing 2,000 characters takes a while).
pub const LONG_TEXT_CHARS: usize = 240;

/// v0.2.2: plain text fields take typed text up to this many characters;
/// longer text is pasted (one Ctrl+V, the clipboard put back afterwards),
/// so the wait after release doesn't grow with the length of what was said.
/// Search boxes, address bars and terminals are always typed (autocomplete,
/// shells); rich editors (Google Docs...) always pasted.
pub const TYPE_MAX_CHARS: usize = 240;

/// How v0.2.2 inserts `chars` characters into `t` (see TYPE_MAX_CHARS).
pub fn insert_plan(t: &Target, chars: usize) -> InsertMethod {
    match (t.method, t.kind) {
        (InsertMethod::Type, FieldKind::Text) if chars > TYPE_MAX_CHARS => InsertMethod::Paste,
        (m, _) => m,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fi(exe: &str, title: &str, ct: &str) -> FocusInfo {
        FocusInfo { exe: exe.into(), window_title: title.into(), control_type: ct.into(), has_element: true, ..Default::default() }
    }

    #[test]
    fn insert_plan_pastes_long_plain_text_only() {
        let t = classify(&fi("mousepad", "Untitled - Mousepad", "Edit"), false);
        assert_eq!(t.method, InsertMethod::Type);
        assert_eq!(insert_plan(&t, 40), InsertMethod::Type);
        assert_eq!(insert_plan(&t, TYPE_MAX_CHARS + 1), InsertMethod::Paste);
        // Search boxes and terminals keep typing; Docs keeps pasting.
        let mut f = fi("chrome.exe", "YouTube - Google Chrome", "Edit");
        f.aria_role = "combobox".into();
        f.name = "Search".into();
        let s = classify(&f, false);
        assert_eq!(insert_plan(&s, 1000), InsertMethod::Type);
        let term = classify(&fi("konsole", "~ : bash", "Terminal"), false);
        assert_eq!(insert_plan(&term, 1000), InsertMethod::Type);
        let docs = classify(&fi("chrome.exe", "Notes - Google Docs - Google Chrome", "Document"), false);
        assert_eq!(insert_plan(&docs, 10), InsertMethod::Paste);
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

    fn at(exe: &str, title: &str, role: &str, states: &[u32], attrs: &[(&str, &str)]) -> FocusInfo {
        let a = AtspiFocus {
            role: role.into(),
            exe: exe.into(),
            frame_title: title.into(),
            states: states.iter().fold(0u64, |b, s| b | (1u64 << s)),
            attrs: attrs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            ..Default::default()
        };
        from_atspi(&a)
    }

    #[test]
    fn linux_atspi() {
        use atspi_state::*;
        // Firefox on Linux, Google Docs: the em dash before the browser name.
        let t = classify(&at("firefox", "Robot notes - Google Docs — Mozilla Firefox", "document web", &[EDITABLE, FOCUSED], &[]), false);
        assert_eq!((t.kind, t.method, t.app.as_str()), (FieldKind::RichEditor, InsertMethod::Paste, "Google Docs"));
        // Search fields: xml-roles, text-input-type, placeholder.
        let t = classify(&at("chrome", "YouTube - Google Chrome", "entry", &[EDITABLE, SINGLE_LINE], &[("xml-roles", "searchbox")]), false);
        assert_eq!(t.kind, FieldKind::Search);
        let t = classify(&at("firefox", "Amazon — Mozilla Firefox", "entry", &[EDITABLE], &[("text-input-type", "search")]), false);
        assert_eq!(t.kind, FieldKind::Search);
        let t = classify(&at("firefox", "Mozilla Firefox", "entry", &[EDITABLE], &[("id", "urlbar-input")]), false);
        assert_eq!(t.kind, FieldKind::AddressBar);
        // Terminals by role and by process.
        assert_eq!(classify(&at("konsole", "~ : bash — Konsole", "terminal", &[FOCUSED], &[]), false).kind, FieldKind::Terminal);
        assert_eq!(classify(&at("kitty", "kitty", "", &[], &[]), false).kind, FieldKind::Terminal);
        // Password and buttons.
        assert_eq!(classify(&at("firefox", "Sign in", "password text", &[EDITABLE], &[]), false).kind, FieldKind::Password);
        assert_eq!(classify(&at("dolphin", "Home", "push button", &[FOCUSED], &[]), false).kind, FieldKind::NoTarget);
        // A read-only page body isn't a target; a plain editor is.
        assert_eq!(classify(&at("firefox", "News — Mozilla Firefox", "document web", &[FOCUSED], &[]), false).kind, FieldKind::NoTarget);
        let t = classify(&at("kate", "notes.txt — Kate", "text", &[EDITABLE, MULTI_LINE], &[]), false);
        assert_eq!((t.kind, t.app.as_str()), (FieldKind::Text, "Kate"));
        // Unknown process falls back to the AT-SPI application name.
        let a = AtspiFocus { role: "entry".into(), app_name: "Some App".into(), states: 1 << EDITABLE, ..Default::default() };
        assert_eq!(from_atspi(&a).exe, "some-app");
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
