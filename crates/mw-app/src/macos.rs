use mw_core::about;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAboutPanelOptionApplicationIcon, NSAboutPanelOptionApplicationName,
    NSAboutPanelOptionApplicationVersion, NSAboutPanelOptionCredits, NSAboutPanelOptionVersion,
    NSApplication, NSImage, NSLinkAttributeName, NSMutableParagraphStyle,
    NSParagraphStyleAttributeName, NSTextAlignment,
};
use objc2_foundation::{
    MainThreadMarker, NSAttributedString, NSData, NSDictionary, NSMutableAttributedString,
    NSObject, NSRange, NSString, NSURL,
};
use std::sync::OnceLock;

static APP_ICON_PNG: &[u8] = include_bytes!("../assets/app_icon_256.png");

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MeshwatchAboutMenuTarget"]
    struct AboutMenuTarget;

    impl AboutMenuTarget {
        #[unsafe(method(showCustomAboutPanel:))]
        fn show_custom_about_panel(&self, _sender: Option<&AnyObject>) {
            show_native_about_panel();
        }
    }
);

impl AboutMenuTarget {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}

struct SendPtr(*mut AnyObject);
unsafe impl Send for SendPtr {}
unsafe impl Sync for SendPtr {}

static ABOUT_TARGET: OnceLock<SendPtr> = OnceLock::new();

fn load_app_icon() -> Option<Retained<NSImage>> {
    let data = NSData::with_bytes(APP_ICON_PNG);
    NSImage::initWithData(NSImage::alloc(), &data)
}

/// Sets the native macOS Dock/app icon and hooks `meshwatch -> About meshwatch` to show
/// our populated native About panel with version, description, About Me, and clickable links.
pub fn install_app_icon_and_about_menu() {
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
    let Some(app_menu_item) = main_menu.itemAtIndex(0) else {
        return;
    };
    let Some(app_submenu) = app_menu_item.submenu() else {
        return;
    };

    let target_ptr = ABOUT_TARGET.get_or_init(|| {
        let target = AboutMenuTarget::new(mtm);
        let raw = Retained::into_raw(target).cast::<AnyObject>();
        SendPtr(raw)
    });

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
                let target_ref = target_ptr.0.as_ref();
                item.setTarget(target_ref);
                item.setAction(Some(sel!(showCustomAboutPanel:)));
            }
            break;
        }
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
    let copyright_val = NSString::from_str(&format!("© {} · {}", about::AUTHOR_NAME, about::LICENSE));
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
        "{}\n\nAbout Me\n{}\n{}\n\nGitHub: github.com/sv-tools/meshwatch\nWebsite: vilgelm.com",
        about::DESCRIPTION,
        about::AUTHOR_NAME,
        about::AUTHOR_BIO,
    );

    let ns_body = NSString::from_str(&body);
    let attr_str = NSMutableAttributedString::initWithString(
        NSMutableAttributedString::alloc(),
        &ns_body,
    );

    let full_range = NSRange::new(0, ns_body.length());
    let para = NSMutableParagraphStyle::new();
    para.setAlignment(NSTextAlignment::Center);
    unsafe {
        attr_str.addAttribute_value_range(
            NSParagraphStyleAttributeName,
            &para,
            full_range,
        );
    }

    add_link(&attr_str, &body, "github.com/sv-tools/meshwatch", about::REPO_URL);
    add_link(&attr_str, &body, "vilgelm.com", about::WEBSITE_URL);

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
