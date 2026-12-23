//! The Mac app: a window around the report page, and the command that puts it in the Applications folder.

use crate::{Result, last_update, update};
use block2::RcBlock;
use dispatch2::{DispatchQueue, MainThreadBound};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, ProtocolObject, Sel},
    sel,
};
use objc2_app_kit::{
    NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication, NSApplicationDelegate,
    NSBackingStoreType, NSColor, NSEventModifierFlags, NSMenu, NSMenuItem, NSToolbar, NSToolbarDelegate,
    NSToolbarDisplayMode, NSToolbarFlexibleSpaceItemIdentifier, NSToolbarItem, NSToolbarItemGroup,
    NSToolbarItemGroupSelectionMode, NSToolbarItemIdentifier, NSWindow, NSWindowStyleMask, NSWindowToolbarStyle,
};
use objc2_foundation::{
    NSArray, NSBundle, NSNotification, NSObject, NSObjectProtocol, NSRect, NSSize, NSString, ns_string,
};
use objc2_web_kit::{WKNavigation, WKNavigationDelegate, WKWebView};
use serde_json::Value;
use std::{
    cell::{Cell, RefCell},
    env, fs, panic,
    path::Path,
    process::Command,
    ptr::NonNull,
    thread,
    time::{Duration, Instant},
};

/// What macOS knows the app by.
pub const ID: &str = "wellspent.app";

/// Coming back to the app updates the numbers if they are older than this.
const FRESH: Duration = Duration::from_secs(60);

/// Whether this program was started as the app, and not in the terminal.
pub fn is_running() -> bool {
    NSBundle::mainBundle().bundleIdentifier().is_some_and(|id| id.to_string() == ID)
}

/// Opens the window. Returns when the app quits.
pub fn open() -> Result<()> {
    let mtm = MainThreadMarker::new().ok_or("the app has to start on the main thread")?;
    let system = NSApplication::sharedApplication(mtm);
    let app = App::new(mtm);
    system.setDelegate(Some(ProtocolObject::from_ref(&*app)));
    add_menus(&system);
    system.run();
    Ok(())
}

struct Parts {
    window: Retained<NSWindow>,
    page: Retained<WKWebView>,
    /// The names in the switch in the title bar.
    agents: RefCell<Vec<String>>,
    /// When the last update began. The first one waits for the page.
    updated: Cell<Option<Instant>>,
    updating: Cell<bool>,
}

define_class!(
    // SAFETY: NSObject can be subclassed without further conditions, and `App` does not implement `Drop`.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Parts]
    struct App;

    // SAFETY: the methods below have the signatures that Apple documents.
    unsafe impl NSObjectProtocol for App {}

    unsafe impl NSApplicationDelegate for App {
        #[unsafe(method(applicationDidBecomeActive:))]
        fn became_active(&self, _: &NSNotification) {
            if self.ivars().updated.get().is_some_and(|time| time.elapsed() > FRESH) {
                self.update();
            }
        }

        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn quits_with_its_window(&self, _: &NSApplication) -> bool {
            true
        }
    }

    unsafe impl WKNavigationDelegate for App {
        #[unsafe(method(webView:didFinishNavigation:))]
        fn page_loaded(&self, _: &WKWebView, _: Option<&WKNavigation>) {
            if let Some(data) = last_update() {
                self.show(&data);
            }
            self.update();
        }

        // macOS can end the process that draws the page. The window would stay empty after that.
        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn page_lost(&self, _: &WKWebView) {
            self.ivars().agents.take(); // The new page starts with all agents, so the switch has to as well.
            self.load_page();
        }
    }

    unsafe impl NSToolbarDelegate for App {
        #[unsafe(method_id(toolbarDefaultItemIdentifiers:))]
        fn default_items(&self, _: &NSToolbar) -> Retained<NSArray<NSToolbarItemIdentifier>> {
            self.toolbar_items()
        }

        #[unsafe(method_id(toolbarAllowedItemIdentifiers:))]
        fn allowed_items(&self, _: &NSToolbar) -> Retained<NSArray<NSToolbarItemIdentifier>> {
            self.toolbar_items()
        }

        #[unsafe(method_id(toolbar:itemForItemIdentifier:willBeInsertedIntoToolbar:))]
        fn toolbar_item(&self, _: &NSToolbar, id: &NSToolbarItemIdentifier, _: bool) -> Option<Retained<NSToolbarItem>> {
            let names: Vec<_> = self.ivars().agents.borrow().iter().map(|name| NSString::from_str(name)).collect();
            // SAFETY: `App` has the action, and it takes the group.
            let group = unsafe {
                NSToolbarItemGroup::groupWithItemIdentifier_titles_selectionMode_labels_target_action(
                    id,
                    &NSArray::from_retained_slice(&names),
                    NSToolbarItemGroupSelectionMode::SelectOne,
                    None,
                    Some(self),
                    Some(sel!(chooseAgent:)),
                    self.mtm(),
                )
            };
            group.setLabel(ns_string!("Agent"));
            group.setSelectedIndex(0);
            Some(group.into_super())
        }
    }

    impl App {
        #[unsafe(method(chooseAgent:))]
        fn choose_agent(&self, group: &NSToolbarItemGroup) {
            self.script(&format!("choose('view', '{}')", group.selectedIndex()));
        }

        #[unsafe(method(updateNow:))]
        fn update_now(&self, _: Option<&AnyObject>) {
            self.update();
        }
    }
);

impl App {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::Closable
            | NSWindowStyleMask::Miniaturizable
            | NSWindowStyleMask::Resizable;
        // SAFETY: closing the window doesn't release it, because `Parts` still holds it.
        let window = unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                NSRect::ZERO,
                style,
                NSBackingStoreType::Buffered,
                false,
            );
            window.setReleasedWhenClosed(false);
            window
        };
        // SAFETY: a web view without special settings.
        let page = unsafe { WKWebView::new(mtm) };
        page.unregisterDraggedTypes(); // A dropped file would replace the page.
        window.setTitle(ns_string!("Wellspent"));
        window.setContentMinSize(NSSize::new(640.0, 480.0));
        window.setContentView(Some(&page));
        window.setToolbarStyle(NSWindowToolbarStyle::Unified);
        window.setTitlebarAppearsTransparent(true);
        window.setBackgroundColor(Some(&background()));
        NSWindow::setAllowsAutomaticWindowTabbing(false, mtm);

        let parts =
            Parts { window, page, agents: RefCell::default(), updated: Cell::default(), updating: Cell::default() };
        let app = Self::alloc(mtm).set_ivars(parts);
        // SAFETY: this is the signature of NSObject's `init`.
        let app: Retained<Self> = unsafe { msg_send![super(app), init] };
        app.add_toolbar();
        let Parts { window, page, .. } = app.ivars();
        // SAFETY: the delegate lives as long as the app.
        unsafe { page.setNavigationDelegate(Some(ProtocolObject::from_ref(&*app))) };
        app.load_page();
        // The toolbar adds to the height, so the size comes after it.
        window.setContentSize(NSSize::new(1240.0, 900.0));
        window.center();
        window.setFrameAutosaveName(ns_string!("report"));
        window.makeKeyAndOrderFront(None);
        app
    }

    /// Loads the page without statistics. They follow when it has finished.
    fn load_page(&self) {
        // SAFETY: the page needs no address.
        unsafe { self.ivars().page.loadHTMLString_baseURL(&NSString::from_str(include_str!("report.html")), None) };
    }

    /// Gives the window its tall title bar, with a switch in it when there are several agents.
    fn add_toolbar(&self) {
        // Toolbars with the same name share their items, so each set of agents has its own.
        let name = NSString::from_str(&self.ivars().agents.borrow().join(", "));
        let toolbar = NSToolbar::initWithIdentifier(NSToolbar::alloc(self.mtm()), &name);
        toolbar.setDelegate(Some(ProtocolObject::from_ref(self)));
        toolbar.setDisplayMode(NSToolbarDisplayMode::IconOnly);
        self.ivars().window.setToolbar(Some(&toolbar));
    }

    /// The switch, if there are several agents, at the end of the title bar.
    fn toolbar_items(&self) -> Retained<NSArray<NSToolbarItemIdentifier>> {
        // SAFETY: a constant of AppKit.
        let items = [unsafe { NSToolbarFlexibleSpaceItemIdentifier }, ns_string!("agent")];
        let several = self.ivars().agents.borrow().len() > 1;
        NSArray::from_slice(if several { &items } else { &items[..1] })
    }

    /// Reads the newest usage in the background, and then shows it.
    fn update(&self) {
        let Parts { window, updated, updating, .. } = self.ivars();
        if updating.replace(true) {
            return;
        }
        updated.set(Some(Instant::now()));
        let before = window.subtitle().to_string();
        window.setSubtitle(ns_string!("Updating…"));
        let app = MainThreadBound::new(self.retain(), self.mtm());
        thread::spawn(move || {
            let result = panic::catch_unwind(update).unwrap_or_else(|_| Err("the update stopped halfway".into()));
            let result = result.map_err(|error| error.to_string());
            DispatchQueue::main().exec_async(move || {
                let app = app.get(MainThreadMarker::new().expect("the main queue runs on the main thread"));
                app.ivars().updating.set(false);
                match result {
                    Ok(data) => app.show(&data),
                    Err(error) => {
                        app.ivars().window.setSubtitle(&NSString::from_str(&before));
                        app.script(&format!("tell({})", Value::from(error)));
                    }
                }
            });
        });
    }

    /// Shows statistics in the page and in the title bar.
    fn show(&self, data: &Value) {
        let Parts { window, agents, .. } = self.ivars();
        let views = data["views"].as_array().into_iter().flatten();
        let names: Vec<_> = views.filter_map(|view| view["name"].as_str().map(String::from)).collect();
        if *agents.borrow() != names {
            agents.replace(names);
            self.add_toolbar();
            self.script("state.view = '0'");
        }
        self.script(&format!("show({data})"));
        let updated = data["updated"].as_str().unwrap_or_default();
        let subtitle = match &agents.borrow()[..] {
            [only] => format!("{only}, updated {updated}"),
            _ => format!("Updated {updated}"),
        };
        window.setSubtitle(&NSString::from_str(&subtitle));
    }

    /// Runs a script in the page.
    fn script(&self, script: &str) {
        // SAFETY: the page only knows its own functions, and the result is not used.
        unsafe { self.ivars().page.evaluateJavaScript_completionHandler(&NSString::from_str(script), None) };
    }
}

/// The page's background, for the title bar.
fn background() -> Retained<NSColor> {
    let gray = |red: f64, green: f64, blue: f64| {
        NSColor::colorWithSRGBRed_green_blue_alpha(red / 255.0, green / 255.0, blue / 255.0, 1.0)
    };
    let (light, dark) = (gray(255.0, 255.0, 255.0), gray(24.0, 24.0, 26.0));
    let choose = RcBlock::new(move |look: NonNull<NSAppearance>| {
        // SAFETY: macOS passes a valid appearance.
        let (look, names) = unsafe { (look.as_ref(), [NSAppearanceNameAqua, NSAppearanceNameDarkAqua]) };
        let is_dark = look.bestMatchFromAppearancesWithNames(&NSArray::from_slice(&names)).as_deref() == Some(names[1]);
        NonNull::from(if is_dark { &*dark } else { &*light })
    });
    // SAFETY: the block returns one of the two colors, which it keeps alive.
    unsafe { NSColor::colorWithName_dynamicProvider(None, &choose) }
}

/// Fills the menu bar. Each command goes to the first part of the app that knows it. Its key needs Command, and
/// Option or Control where that is in front of it.
fn add_menus(system: &NSApplication) {
    let mtm = system.mtm();
    let bar = NSMenu::new(mtm);
    let add = |title: &str, commands: &[(&str, &str, Sel)]| {
        let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
        for (name, key, action) in commands {
            let modifier = match key.chars().next() {
                Some('⌥') => NSEventModifierFlags::Option,
                Some('⌃') => NSEventModifierFlags::Control,
                _ => NSEventModifierFlags::empty(),
            };
            let (name, key) = (NSString::from_str(name), NSString::from_str(key.trim_start_matches(['⌥', '⌃'])));
            // SAFETY: these actions exist, and take the menu item.
            let item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &name, Some(*action), &key)
            };
            item.setKeyEquivalentModifierMask(NSEventModifierFlags::Command | modifier);
            menu.addItem(&item);
        }
        let item = NSMenuItem::new(mtm);
        item.setSubmenu(Some(&menu));
        bar.addItem(&item);
        menu
    };
    let own = add(
        "Wellspent",
        &[
            ("About Wellspent", "", sel!(orderFrontStandardAboutPanel:)),
            ("Hide Wellspent", "h", sel!(hide:)),
            ("Hide Others", "⌥h", sel!(hideOtherApplications:)),
            ("Show All", "", sel!(unhideAllApplications:)),
            ("Quit Wellspent", "q", sel!(terminate:)),
        ],
    );
    own.insertItem_atIndex(&NSMenuItem::separatorItem(mtm), 4);
    own.insertItem_atIndex(&NSMenuItem::separatorItem(mtm), 1);
    add("File", &[("Close Window", "w", sel!(performClose:))]);
    add("Edit", &[("Copy", "c", sel!(copy:))]);
    add("View", &[("Update Now", "r", sel!(updateNow:)), ("Enter Full Screen", "⌃f", sel!(toggleFullScreen:))]);
    let windows = add("Window", &[("Minimize", "m", sel!(performMiniaturize:)), ("Zoom", "", sel!(performZoom:))]);
    system.setWindowsMenu(Some(&windows));
    system.setMainMenu(Some(&bar));
}

/// Puts the app in a folder. It is made here and not downloaded, so macOS opens it without an Apple signature.
pub fn install(folder: &Path) -> Result<()> {
    let app = folder.join("Wellspent.app");
    let is_ours = || fs::read_to_string(app.join("Contents/Info.plist")).is_ok_and(|info| info.contains(ID));
    if app.exists() && !is_ours() {
        return Err(format!("{} is another app, so it was left alone", app.display()).into());
    }
    let new = folder.join(".wellspent-new");
    let _ = fs::remove_dir_all(&new);
    fs::create_dir_all(new.join("Contents/MacOS"))
        .map_err(|error| format!("cannot write to {}: {error}", folder.display()))?;
    fs::create_dir_all(new.join("Contents/Resources"))?;
    fs::write(new.join("Contents/Info.plist"), info())?;
    fs::write(new.join("Contents/Resources/AppIcon.icns"), include_bytes!("../assets/AppIcon.icns"))?;
    fs::write(new.join("Contents/Resources/LICENSE"), include_str!("../LICENSE"))?;
    fs::write(new.join("Contents/Resources/NOTICE"), include_str!("../NOTICE"))?;
    fs::copy(env::current_exe()?, new.join("Contents/MacOS/wellspent"))?;
    let signed = Command::new("codesign").args(["--force", "--sign", "-"]).arg(&new).output()?;
    if !signed.status.success() {
        return Err(format!("codesign failed: {}", String::from_utf8_lossy(&signed.stderr)).into());
    }
    if app.exists() {
        fs::remove_dir_all(&app)?;
    }
    fs::rename(new, &app)?;
    println!("Wellspent is now in {}.", folder.display());
    Ok(())
}

/// Describes the app to macOS.
fn info() -> String {
    let version = env!("CARGO_PKG_VERSION");
    let reason = "Some of your projects are in this folder. Wellspent checks which git repository they belong to.";
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>{ID}</string>
  <key>CFBundleName</key><string>Wellspent</string>
  <key>CFBundleExecutable</key><string>wellspent</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>{version}</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>LSMinimumSystemVersion</key><string>14.5</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSDesktopFolderUsageDescription</key><string>{reason}</string>
  <key>NSDocumentsFolderUsageDescription</key><string>{reason}</string>
  <key>NSDownloadsFolderUsageDescription</key><string>{reason}</string>
</dict>
</plist>
"#
    )
}
