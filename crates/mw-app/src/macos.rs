use crate::mcp::{AppEvent, MenuExportKind};
use crate::recent::format_recent_labels;
use mw_core::about;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::{AnyThread, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAboutPanelOptionApplicationIcon, NSAboutPanelOptionApplicationName,
    NSAboutPanelOptionApplicationVersion, NSAboutPanelOptionCredits, NSAboutPanelOptionVersion,
    NSApplication, NSEventModifierFlags, NSImage, NSLinkAttributeName, NSMenu, NSMenuItem,
    NSModalResponseOK, NSMutableParagraphStyle, NSOpenPanel, NSParagraphStyleAttributeName,
    NSSavePanel, NSTextAlignment,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSAttributedString, NSData, NSDictionary, NSMutableAttributedString,
    NSObject, NSRange, NSString, NSURL,
};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use winit::event_loop::EventLoopProxy;

static APP_ICON_PNG: &[u8] = include_bytes!("../assets/app_icon_256.png");

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MeshwatchMenuTarget"]
    struct MenuTarget;

    impl MenuTarget {
        #[unsafe(method(showCustomAboutPanel:))]
        fn show_custom_about_panel(&self, _sender: Option<&AnyObject>) {
            show_native_about_panel();
        }

        #[unsafe(method(showLicenseDialog:))]
        fn show_license_dialog(&self, _sender: Option<&AnyObject>) {
            send_event(AppEvent::ShowLicenseDialog);
        }

        #[unsafe(method(openDocument:))]
        fn open_document(&self, _sender: Option<&AnyObject>) {
            show_open_file_dialog();
        }

        #[unsafe(method(openRecentFile:))]
        fn open_recent_file(&self, sender: Option<&NSMenuItem>) {
            let Some(item) = sender else { return };
            let idx = item.tag();
            if idx < 0 {
                return;
            }
            let path = RECENT_PATHS
                .get_or_init(|| Mutex::new(Vec::new()))
                .lock()
                .ok()
                .and_then(|list| list.get(idx as usize).cloned());
            if let Some(path) = path {
                send_event(AppEvent::OpenFiles(vec![path]));
            }
        }

        #[unsafe(method(clearRecentFiles:))]
        fn clear_recent_files(&self, _sender: Option<&AnyObject>) {
            send_event(AppEvent::ClearRecentFiles);
        }

        #[unsafe(method(saveAsGlb:))]
        fn save_as_glb(&self, _sender: Option<&AnyObject>) {
            show_save_dialog(MenuExportKind::Glb);
        }

        #[unsafe(method(exportObj:))]
        fn export_obj(&self, _sender: Option<&AnyObject>) {
            show_save_dialog(MenuExportKind::Obj);
        }

        #[unsafe(method(exportStl:))]
        fn export_stl(&self, _sender: Option<&AnyObject>) {
            show_save_dialog(MenuExportKind::Stl);
        }

        #[unsafe(method(exportPly:))]
        fn export_ply(&self, _sender: Option<&AnyObject>) {
            show_save_dialog(MenuExportKind::Ply);
        }

        #[unsafe(method(exportScreenshotPng:))]
        fn export_screenshot_png(&self, _sender: Option<&AnyObject>) {
            show_save_dialog(MenuExportKind::ScreenshotPng);
        }

        #[unsafe(method(exportReportCardPng:))]
        fn export_report_card_png(&self, _sender: Option<&AnyObject>) {
            show_save_dialog(MenuExportKind::ReportCardPng);
        }

        #[unsafe(method(exportReportJson:))]
        fn export_report_json(&self, _sender: Option<&AnyObject>) {
            show_save_dialog(MenuExportKind::ReportJson);
        }

        #[unsafe(method(reloadActiveTab:))]
        fn reload_active_tab(&self, _sender: Option<&AnyObject>) {
            send_event(AppEvent::ReloadActive);
        }

        #[unsafe(method(closeActiveTab:))]
        fn close_active_tab(&self, _sender: Option<&AnyObject>) {
            send_event(AppEvent::CloseActiveTab);
        }
    }
);

impl MenuTarget {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}

struct SendPtr<T>(*mut T);
unsafe impl<T> Send for SendPtr<T> {}
unsafe impl<T> Sync for SendPtr<T> {}

static MENU_TARGET: OnceLock<SendPtr<AnyObject>> = OnceLock::new();
static RECENT_MENU: OnceLock<SendPtr<NSMenu>> = OnceLock::new();
static EVENT_PROXY: OnceLock<EventLoopProxy<AppEvent>> = OnceLock::new();
static RECENT_PATHS: OnceLock<Mutex<Vec<PathBuf>>> = OnceLock::new();
static ACTIVE_STEM: OnceLock<Mutex<Option<String>>> = OnceLock::new();
static PENDING_OPEN_FILES: OnceLock<Mutex<Vec<PathBuf>>> = OnceLock::new();

pub fn set_active_asset_stem(stem: Option<&str>) {
    if let Ok(mut guard) = ACTIVE_STEM.get_or_init(|| Mutex::new(None)).lock() {
        *guard = stem.map(str::to_string);
    }
}

/// Drains any file paths delivered by macOS Finder (`application:openURLs:` / `openFile:`)
/// before the window finished initializing.
pub fn take_pending_open_files() -> Vec<PathBuf> {
    PENDING_OPEN_FILES
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .map(|mut guard| std::mem::take(&mut *guard))
        .unwrap_or_default()
}

/// Safely attaches `application:openURLs:` and `application:openFile:` methods to winit's
/// existing `NSApplicationDelegate` class (without replacing winit's delegate) so Finder
/// double-clicks and "Open With -> meshwatch" open `.glb`/`.gltf` files directly.
pub fn install_finder_open_handler() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let delegate: Option<Retained<AnyObject>> = unsafe { msg_send![&*app, delegate] };
    let Some(delegate) = delegate else {
        return;
    };
    let cls: &AnyClass = delegate.class();
    let cls_ptr = (cls as *const AnyClass).cast_mut();

    unsafe {
        if !cls.responds_to(sel!(application:openURLs:)) {
            let imp: Imp = std::mem::transmute::<
                unsafe extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, *mut NSArray<NSURL>),
                Imp,
            >(finder_open_urls);
            let _ = objc2::ffi::class_addMethod(
                cls_ptr.cast(),
                sel!(application:openURLs:),
                imp,
                c"v@:@@".as_ptr(),
            );
        }

        if !cls.responds_to(sel!(application:openFile:)) {
            let imp: Imp = std::mem::transmute::<
                unsafe extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, *mut NSString) -> Bool,
                Imp,
            >(finder_open_file);
            let _ = objc2::ffi::class_addMethod(
                cls_ptr.cast(),
                sel!(application:openFile:),
                imp,
                c"B@:@@".as_ptr(),
            );
        }
    }
}

unsafe extern "C" fn finder_open_urls(
    _this: *mut AnyObject,
    _cmd: Sel,
    _app: *mut AnyObject,
    urls: *mut NSArray<NSURL>,
) {
    if urls.is_null() {
        return;
    }
    let urls_ref = unsafe { &*urls };
    let mut paths = Vec::new();
    for url in urls_ref.iter() {
        if let Some(ns_path) = url.path() {
            paths.push(PathBuf::from(ns_path.to_string()));
        }
    }
    deliver_finder_paths(paths);
}

unsafe extern "C" fn finder_open_file(
    _this: *mut AnyObject,
    _cmd: Sel,
    _app: *mut AnyObject,
    filename: *mut NSString,
) -> Bool {
    if filename.is_null() {
        return Bool::NO;
    }
    let ns_path = unsafe { &*filename };
    let path = PathBuf::from(ns_path.to_string());
    deliver_finder_paths(vec![path]);
    Bool::YES
}

fn deliver_finder_paths(paths: Vec<PathBuf>) {
    if paths.is_empty() {
        return;
    }
    if let Some(proxy) = EVENT_PROXY.get() {
        let _ = proxy.send_event(AppEvent::OpenFiles(paths));
    } else if let Ok(mut guard) = PENDING_OPEN_FILES
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
    {
        guard.extend(paths);
    }
}

/// Opens the native save dialog to export a Validation Report Card PNG.
pub fn show_export_report_card_dialog() {
    show_save_dialog(MenuExportKind::ReportCardPng);
}

fn send_event(event: AppEvent) {
    if let Some(proxy) = EVENT_PROXY.get() {
        let _ = proxy.send_event(event);
    }
}

fn load_app_icon() -> Option<Retained<NSImage>> {
    let data = NSData::with_bytes(APP_ICON_PNG);
    NSImage::initWithData(NSImage::alloc(), &data)
}

fn menu_target(mtm: MainThreadMarker) -> &'static AnyObject {
    let ptr = MENU_TARGET.get_or_init(|| {
        let target = MenuTarget::new(mtm);
        let raw = Retained::into_raw(target).cast::<AnyObject>();
        SendPtr(raw)
    });
    unsafe { &*ptr.0 }
}

/// Sets the native macOS Dock/app icon, hooks `meshwatch -> About meshwatch`, and installs
/// the native `File` menu (`Open...`, `Open Recent`, `Reload`, `Close Tab`).
pub fn install_app_icon_and_menus(proxy: EventLoopProxy<AppEvent>, initial_recent: &[PathBuf]) {
    let _ = EVENT_PROXY.set(proxy);

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);

    if let Some(icon) = load_app_icon() {
        unsafe {
            app.setApplicationIconImage(Some(&icon));
        }
    }

    let Some(main_menu) = app.mainMenu() else {
        return;
    };

    let target = menu_target(mtm);

    // 1. Hook `meshwatch -> About meshwatch`
    if let Some(app_menu_item) = main_menu.itemAtIndex(0)
        && let Some(app_submenu) = app_menu_item.submenu()
    {
        let count = app_submenu.numberOfItems();
        for i in 0..count {
            let Some(item) = app_submenu.itemAtIndex(i) else {
                continue;
            };
            let is_about = item.action() == Some(sel!(orderFrontStandardAboutPanel:))
                || item
                    .title()
                    .to_string()
                    .to_ascii_lowercase()
                    .starts_with("about ");
            if is_about {
                unsafe {
                    item.setTarget(Some(target));
                    item.setAction(Some(sel!(showCustomAboutPanel:)));
                }
                let license_item = make_menu_item(
                    mtm,
                    "License…",
                    "",
                    NSEventModifierFlags::empty(),
                    Some(target),
                    Some(sel!(showLicenseDialog:)),
                );
                app_submenu.insertItem_atIndex(&license_item, i + 1);
                break;
            }
        }
    }

    // 2. Install native `File` menu right next to the application menu
    install_file_menu(mtm, &main_menu, target);
    update_recent_files_menu(initial_recent);
    install_finder_open_handler();
}

fn install_file_menu(mtm: MainThreadMarker, main_menu: &NSMenu, target: &AnyObject) {
    let file_title = NSString::from_str("File");
    let file_menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &file_title);
    file_menu.setAutoenablesItems(false);

    // Open... (Cmd+O)
    let open_item = make_menu_item(
        mtm,
        "Open…",
        "o",
        NSEventModifierFlags::Command,
        Some(target),
        Some(sel!(openDocument:)),
    );
    file_menu.addItem(&open_item);

    // Open Recent submenu
    let recent_title = NSString::from_str("Open Recent");
    let recent_menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &recent_title);
    recent_menu.setAutoenablesItems(false);

    let recent_parent = make_menu_item(
        mtm,
        "Open Recent",
        "",
        NSEventModifierFlags::empty(),
        None,
        None,
    );
    recent_parent.setSubmenu(Some(&recent_menu));
    file_menu.addItem(&recent_parent);

    let raw_recent = Retained::into_raw(recent_menu);
    let _ = RECENT_MENU.set(SendPtr(raw_recent));

    file_menu.addItem(&NSMenuItem::separatorItem(mtm));

    // Save As... (Shift+Cmd+S) — self-contained .glb with embedded PNG PBR textures
    let save_as_item = make_menu_item(
        mtm,
        "Save As…",
        "s",
        NSEventModifierFlags::Command | NSEventModifierFlags::Shift,
        Some(target),
        Some(sel!(saveAsGlb:)),
    );
    file_menu.addItem(&save_as_item);

    // Export submenu
    let export_title = NSString::from_str("Export");
    let export_menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &export_title);
    export_menu.setAutoenablesItems(false);

    export_menu.addItem(&make_menu_item(
        mtm,
        "Wavefront OBJ (.obj + .mtl)…",
        "",
        NSEventModifierFlags::empty(),
        Some(target),
        Some(sel!(exportObj:)),
    ));
    export_menu.addItem(&make_menu_item(
        mtm,
        "Binary STL (.stl)…",
        "",
        NSEventModifierFlags::empty(),
        Some(target),
        Some(sel!(exportStl:)),
    ));
    export_menu.addItem(&make_menu_item(
        mtm,
        "Stanford PLY (.ply)…",
        "",
        NSEventModifierFlags::empty(),
        Some(target),
        Some(sel!(exportPly:)),
    ));
    export_menu.addItem(&NSMenuItem::separatorItem(mtm));
    export_menu.addItem(&make_menu_item(
        mtm,
        "Screenshot (.png)…",
        "",
        NSEventModifierFlags::empty(),
        Some(target),
        Some(sel!(exportScreenshotPng:)),
    ));
    export_menu.addItem(&make_menu_item(
        mtm,
        "Validation Report Card (.png)…",
        "",
        NSEventModifierFlags::empty(),
        Some(target),
        Some(sel!(exportReportCardPng:)),
    ));
    export_menu.addItem(&make_menu_item(
        mtm,
        "Validation Report (.json)…",
        "",
        NSEventModifierFlags::empty(),
        Some(target),
        Some(sel!(exportReportJson:)),
    ));

    let export_parent =
        make_menu_item(mtm, "Export", "", NSEventModifierFlags::empty(), None, None);
    export_parent.setSubmenu(Some(&export_menu));
    file_menu.addItem(&export_parent);

    file_menu.addItem(&NSMenuItem::separatorItem(mtm));

    // Reload (Cmd+R)
    let reload_item = make_menu_item(
        mtm,
        "Reload",
        "r",
        NSEventModifierFlags::Command,
        Some(target),
        Some(sel!(reloadActiveTab:)),
    );
    file_menu.addItem(&reload_item);

    // Close Tab (Cmd+W)
    let close_item = make_menu_item(
        mtm,
        "Close Tab",
        "w",
        NSEventModifierFlags::Command,
        Some(target),
        Some(sel!(closeActiveTab:)),
    );
    file_menu.addItem(&close_item);

    let file_menu_item = NSMenuItem::new(mtm);
    file_menu_item.setTitle(&file_title);
    file_menu_item.setSubmenu(Some(&file_menu));

    let insert_idx = if main_menu.numberOfItems() > 0 { 1 } else { 0 };
    main_menu.insertItem_atIndex(&file_menu_item, insert_idx);
}

fn make_menu_item(
    mtm: MainThreadMarker,
    title: &str,
    key_equivalent: &str,
    modifiers: NSEventModifierFlags,
    target: Option<&AnyObject>,
    action: Option<objc2::runtime::Sel>,
) -> Retained<NSMenuItem> {
    let ns_title = NSString::from_str(title);
    let ns_key = NSString::from_str(key_equivalent);
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &ns_title,
            action,
            &ns_key,
        )
    };
    if !key_equivalent.is_empty() {
        item.setKeyEquivalentModifierMask(modifiers);
    }
    unsafe {
        item.setTarget(target);
    }
    item
}

/// Rebuilds the `File -> Open Recent` submenu from the current MRU file list.
pub fn update_recent_files_menu(recent: &[PathBuf]) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(menu_ptr) = RECENT_MENU.get() else {
        return;
    };
    let recent_menu = unsafe { &*menu_ptr.0 };
    let target = menu_target(mtm);

    if let Ok(mut guard) = RECENT_PATHS.get_or_init(|| Mutex::new(Vec::new())).lock() {
        *guard = recent.to_vec();
    }

    recent_menu.removeAllItems();

    if recent.is_empty() {
        let empty_item = make_menu_item(
            mtm,
            "No Recent Files",
            "",
            NSEventModifierFlags::empty(),
            None,
            None,
        );
        empty_item.setEnabled(false);
        recent_menu.addItem(&empty_item);
    } else {
        let labels = format_recent_labels(recent);
        for (idx, (label, path)) in labels.iter().zip(recent.iter()).enumerate() {
            let item = make_menu_item(
                mtm,
                label,
                "",
                NSEventModifierFlags::empty(),
                Some(target),
                Some(sel!(openRecentFile:)),
            );
            item.setTag(idx as isize);
            let tooltip = NSString::from_str(&path.display().to_string());
            item.setToolTip(Some(&tooltip));
            recent_menu.addItem(&item);
        }
    }

    recent_menu.addItem(&NSMenuItem::separatorItem(mtm));

    let clear_item = make_menu_item(
        mtm,
        "Clear Menu",
        "",
        NSEventModifierFlags::empty(),
        Some(target),
        Some(sel!(clearRecentFiles:)),
    );
    clear_item.setEnabled(!recent.is_empty());
    recent_menu.addItem(&clear_item);
}

/// Opens a native macOS `NSOpenPanel` allowing multi-selection of `.glb`/`.gltf` models
/// (or `.png`/`.jpg` textures to attach to the active tab).
pub fn show_open_file_dialog() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseFiles(true);
    panel.setCanChooseDirectories(false);
    panel.setAllowsMultipleSelection(true);
    let title = NSString::from_str("Open .glb / .gltf Asset");
    panel.setTitle(Some(&title));

    let response = panel.runModal();
    if response != NSModalResponseOK {
        return;
    }

    let urls = panel.URLs();
    let mut paths = Vec::new();
    for url in urls.iter() {
        if let Some(ns_path) = url.path() {
            paths.push(PathBuf::from(ns_path.to_string()));
        }
    }

    if !paths.is_empty() {
        send_event(AppEvent::OpenFiles(paths));
    }
}

/// Opens a native macOS `NSSavePanel` for Save As (.glb) or Export (.obj/.stl/.ply/.png/.json).
fn show_save_dialog(kind: MenuExportKind) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let stem = ACTIVE_STEM
        .get_or_init(|| Mutex::new(None))
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_else(|| "asset".to_string());

    let (title, default_name) = match kind {
        MenuExportKind::Glb => ("Save Self-Contained GLB", format!("{stem}.glb")),
        MenuExportKind::Obj => ("Export Wavefront OBJ", format!("{stem}.obj")),
        MenuExportKind::Stl => ("Export Binary STL", format!("{stem}.stl")),
        MenuExportKind::Ply => ("Export Stanford PLY", format!("{stem}.ply")),
        MenuExportKind::ScreenshotPng => ("Export Viewport Screenshot", format!("{stem}.png")),
        MenuExportKind::ReportCardPng => {
            ("Export Validation Report Card", format!("{stem}_card.png"))
        }
        MenuExportKind::ReportJson => ("Export Validation Report", format!("{stem}_report.json")),
    };

    let panel = NSSavePanel::savePanel(mtm);
    panel.setCanCreateDirectories(true);
    let ns_title = NSString::from_str(title);
    panel.setTitle(Some(&ns_title));
    let ns_name = NSString::from_str(&default_name);
    panel.setNameFieldStringValue(&ns_name);

    if panel.runModal() != NSModalResponseOK {
        return;
    }

    if let Some(url) = panel.URL()
        && let Some(ns_path) = url.path()
    {
        send_event(AppEvent::ExportActive {
            kind,
            path: PathBuf::from(ns_path.to_string()),
        });
    }
}

/// Displays the native macOS standard About panel populated with meshwatch info & clickable links.
pub fn show_native_about_panel() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let credits = build_credits_attributed_string();

    let mut keys = Vec::new();
    let mut vals: Vec<Retained<AnyObject>> = Vec::new();

    unsafe {
        keys.push(NSAboutPanelOptionApplicationName);
        vals.push(Retained::into_super(Retained::into_super(
            NSString::from_str(about::APP_NAME),
        )));

        keys.push(NSAboutPanelOptionApplicationVersion);
        vals.push(Retained::into_super(Retained::into_super(
            NSString::from_str(about::VERSION),
        )));

        keys.push(NSAboutPanelOptionVersion);
        vals.push(Retained::into_super(Retained::into_super(
            NSString::from_str(""),
        )));

        keys.push(NSAboutPanelOptionCredits);
        vals.push(Retained::into_super(Retained::into_super(credits)));

        if let Some(icon) = load_app_icon() {
            keys.push(NSAboutPanelOptionApplicationIcon);
            vals.push(Retained::into_super(Retained::into_super(icon)));
        }
    }

    let copyright_key = NSString::from_str("Copyright");
    let copyright_val =
        NSString::from_str(&format!("© {} · {}", about::AUTHOR_NAME, about::LICENSE));
    keys.push(&*copyright_key);
    vals.push(Retained::into_super(Retained::into_super(copyright_val)));

    let val_refs: Vec<&AnyObject> = vals.iter().map(|v| &**v).collect();
    let options = NSDictionary::from_slices(&keys, &val_refs);

    unsafe {
        app.orderFrontStandardAboutPanelWithOptions(&options);
    }
}

fn build_credits_attributed_string() -> Retained<NSAttributedString> {
    let body = format!(
        "{}\n\nGitHub: github.com/sv-tools/meshwatch\nWebsite: vilgelm.com\nSponsor: github.com/sponsors/SVilgelm",
        about::DESCRIPTION,
    );

    let ns_body = NSString::from_str(&body);
    let attr_str =
        NSMutableAttributedString::initWithString(NSMutableAttributedString::alloc(), &ns_body);

    let full_range = NSRange::new(0, ns_body.length());
    let para = NSMutableParagraphStyle::new();
    para.setAlignment(NSTextAlignment::Center);
    unsafe {
        attr_str.addAttribute_value_range(NSParagraphStyleAttributeName, &para, full_range);
    }

    add_link(
        &attr_str,
        &body,
        "github.com/sv-tools/meshwatch",
        about::REPO_URL,
    );
    add_link(&attr_str, &body, "vilgelm.com", about::WEBSITE_URL);
    add_link(
        &attr_str,
        &body,
        "github.com/sponsors/SVilgelm",
        about::SPONSOR_URL,
    );

    Retained::into_super(attr_str)
}

fn add_link(attr_str: &NSMutableAttributedString, full_text: &str, needle: &str, url_str: &str) {
    let Some(byte_start) = full_text.find(needle) else {
        return;
    };
    let utf16_start = full_text[..byte_start].encode_utf16().count();
    let utf16_len = needle.encode_utf16().count();
    let range = NSRange::new(utf16_start, utf16_len);

    let ns_url_str = NSString::from_str(url_str);
    if let Some(url) = NSURL::URLWithString(&ns_url_str) {
        unsafe {
            attr_str.addAttribute_value_range(NSLinkAttributeName, &url, range);
        }
    }
}
