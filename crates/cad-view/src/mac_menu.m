#import <AppKit/AppKit.h>
#import <objc/runtime.h>

extern void cascade_menu_action(int tag);
extern bool cascade_open_scene_path(const char *path);

static void cascade_open_files(id delegate, SEL selector, NSApplication *app, NSArray<NSString *> *files) {
    (void)delegate;
    (void)selector;
    BOOL accepted = NO;
    for (NSString *file in files) {
        if (cascade_open_scene_path(file.fileSystemRepresentation)) {
            accepted = YES;
        }
    }
    [app replyToOpenOrPrint:accepted ? NSApplicationDelegateReplySuccess : NSApplicationDelegateReplyFailure];
}

static void cascade_open_urls(id delegate, SEL selector, NSApplication *app, NSArray<NSURL *> *urls) {
    (void)delegate;
    (void)selector;
    (void)app;
    for (NSURL *url in urls) {
        NSString *host = url.host;
        if (url.isFileURL && (host.length == 0 || [host caseInsensitiveCompare:@"localhost"] == NSOrderedSame)) {
            cascade_open_scene_path(url.fileSystemRepresentation);
        }
    }
}

bool cascade_install_open_documents(void) {
    id delegate = NSApp.delegate;
    if (delegate == nil) {
        return false;
    }
    Class cls = object_getClass(delegate);
    SEL openFiles = @selector(application:openFiles:);
    SEL openURLs = @selector(application:openURLs:);
    if ([delegate respondsToSelector:openFiles] || [delegate respondsToSelector:openURLs]) {
        return false;
    }
    if (!class_addMethod(cls, openFiles, (IMP)cascade_open_files, "v@:@@")
        || !class_addMethod(cls, openURLs, (IMP)cascade_open_urls, "v@:@@")) {
        return false;
    }
    // Refresh AppKit's optional-selector checks without replacing winit's delegate.
    // This runs before the event loop, so cold Finder requests see the callbacks.
    NSApp.delegate = nil;
    NSApp.delegate = delegate;
    return true;
}

// The matching Rust commands and these registrations are checked together.
typedef NS_ENUM(int, PlonkMenuTag) {
    PlonkMenuOpen = 1,
    PlonkMenuSave = 2,
    PlonkMenuSaveAs = 3,
    PlonkMenuImportStep = 4,
    PlonkMenuExportStl = 5,
    PlonkMenuExportStep = 6,
    PlonkMenuUndo = 7,
    PlonkMenuRedo = 8,
    PlonkMenuToggleLayers = 9,
    PlonkMenuToggleInspector = 10,
    PlonkMenuToggleGrid = 11,
    PlonkMenuToggleSnap = 12,
    PlonkMenuResetView = 13,
    PlonkMenuToggleTransparency = 14,
    PlonkMenuCommandPalette = 15,
    PlonkMenuOpenCura = 16,
    PlonkMenuSlicePrint = 17,
    PlonkMenuMotionStudio = 18,
    PlonkMenuFitCheck = 19,
    PlonkMenuEnclosure = 20,
    PlonkMenuAnimate = 21,
    PlonkMenuExportUsdz = 22,
    PlonkMenuDuplicate = 23,
    PlonkMenuSaveVersion = 24,
    PlonkMenuSelectAll = 25,
    PlonkMenuImportScan = 26,
    PlonkMenuExport3mf = 27,
    PlonkMenuCustomiseToolbar = 28,
    PlonkMenuKeyboardShortcuts = 57,
    PlonkMenuExportRender = 29,
    PlonkMenuViewTop = 30,
    PlonkMenuViewBottom = 31,
    PlonkMenuViewFront = 32,
    PlonkMenuViewBack = 33,
    PlonkMenuViewLeft = 34,
    PlonkMenuViewRight = 35,
    PlonkMenuViewIso = 36,
    PlonkMenuOrthographic = 37,
    PlonkMenuPerspective = 38,
    PlonkMenuImportStl = 39,
    PlonkMenuThemeDark = 40,
    PlonkMenuThemeLight = 41,
    PlonkMenuThemeMidnight = 42,
    PlonkMenuThemeSakura = 43,
    PlonkMenuThemeMatcha = 44,
    PlonkMenuThemeHighContrast = 45,
    PlonkMenuThemeCustom = 46,
    PlonkMenuExportManifest = 56,
    PlonkMenuCalmMode = 60,
    PlonkMenuDetailSimple = 61,
    PlonkMenuDetailFull = 62,
    PlonkMenuSettings = 63,
    PlonkMenuResetPanels = 64,
    PlonkMenuEngineOcct = 50,
    PlonkMenuEnginePlop = 51,
    PlonkMenuExportPartsReport = 52,
    PlonkMenuShowSchematic = 80,
    PlonkMenuShowBoard = 81,
    PlonkMenuShowDesign = 82,
    PlonkMenuRoadmap = 83,
    PlonkMenuShowPrint = 85,
    PlonkMenuWhatsNew = 86,
    PlonkMenuSurfaceTexture = 87,
    PlonkMenuQuit = 90,
};

@interface CascadeMenuTarget : NSObject
@end

@implementation CascadeMenuTarget
- (void)choose:(NSMenuItem *)item { cascade_menu_action((int)item.tag); }
@end

static CascadeMenuTarget *target;
static NSMenuItem *undo, *redo, *layers, *inspector, *grid, *snap, *opacity, *occt, *plop;

static NSMenu *submenu(NSMenu *bar, NSString *title) {
    NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:title action:NULL keyEquivalent:@""];
    NSMenu *menu = [[NSMenu alloc] initWithTitle:title];
    [bar addItem:item];
    item.submenu = menu;
    return menu;
}

static NSMenuItem *standard(NSMenu *menu, NSString *title, SEL selector, NSString *key) {
    return [menu addItemWithTitle:title action:selector keyEquivalent:key];
}

static NSMenuItem *command(NSMenu *menu, NSString *title, NSString *key,
                           NSEventModifierFlags modifiers, PlonkMenuTag tag) {
    NSMenuItem *item = standard(menu, title, @selector(choose:), key);
    item.target = target;
    item.tag = tag;
    item.keyEquivalentModifierMask = modifiers;
    return item;
}

void cascade_install_menu(void) {
    target = [CascadeMenuTarget new];
    const NSEventModifierFlags cmd = NSEventModifierFlagCommand;
    const NSEventModifierFlags shift = NSEventModifierFlagShift;
    NSMenu *bar = [NSMenu new];
    NSMenu *app = submenu(bar, @"Plonk");
    standard(app, @"About Plonk", @selector(orderFrontStandardAboutPanel:), @"");
    [app addItem:NSMenuItem.separatorItem];
    standard(app, @"Hide Plonk", @selector(hide:), @"h");
    standard(app, @"Hide Others", @selector(hideOtherApplications:), @"h").keyEquivalentModifierMask =
        cmd | NSEventModifierFlagOption;
    standard(app, @"Show All", @selector(unhideAllApplications:), @"");
    [app addItem:NSMenuItem.separatorItem];
    command(app, @"Settings…", @",", cmd, PlonkMenuSettings);
    [app addItem:NSMenuItem.separatorItem];
    command(app, @"Quit Plonk", @"q", cmd, PlonkMenuQuit);

    NSMenu *file = submenu(bar, @"File");
    command(file, @"Open…", @"o", cmd, PlonkMenuOpen);
    standard(file, @"Close Window", @selector(performClose:), @"w");
    [file addItem:NSMenuItem.separatorItem];
    command(file, @"Save", @"s", cmd, PlonkMenuSave);
    command(file, @"Save As…", @"s", cmd | shift, PlonkMenuSaveAs);
    command(file, @"Save Version…", @"s", cmd | NSEventModifierFlagOption, PlonkMenuSaveVersion);
    [file addItem:NSMenuItem.separatorItem];
    // recent_menu.rs adds the DXF, CSV, SVG and KiCad imports to this submenu at run time.
    NSMenu *import = submenu(file, @"Import");
    command(import, @"STEP…", @"", 0, PlonkMenuImportStep);
    command(import, @"STL…", @"", 0, PlonkMenuImportStl);
    command(import, @"Scan…", @"", 0, PlonkMenuImportScan);
    NSMenu *export = submenu(file, @"Export");
    command(export, @"STL…", @"", 0, PlonkMenuExportStl);
    command(export, @"3MF…", @"", 0, PlonkMenuExport3mf);
    command(export, @"Body Name Manifest…", @"", 0, PlonkMenuExportManifest);
    command(export, @"Render (PNG)…", @"", 0, PlonkMenuExportRender);
    command(export, @"STEP…", @"", 0, PlonkMenuExportStep);
    command(export, @"USDZ for iPhone AR…", @"", 0, PlonkMenuExportUsdz);
    command(export, @"Parts Report (CSV)…", @"", 0, PlonkMenuExportPartsReport);
    [export addItem:NSMenuItem.separatorItem];
    command(export, @"Open in Cura", @"", 0, PlonkMenuOpenCura);
    command(export, @"Slice & Export…", @"", 0, PlonkMenuSlicePrint);
    command(export, @"Surface Texture…", @"", 0, PlonkMenuSurfaceTexture);

    NSMenu *edit = submenu(bar, @"Edit");
    edit.autoenablesItems = NO;
    undo = command(edit, @"Undo", @"z", cmd, PlonkMenuUndo);
    redo = command(edit, @"Redo", @"z", cmd | shift, PlonkMenuRedo);
    [edit addItem:NSMenuItem.separatorItem];
    command(edit, @"Duplicate", @"d", cmd, PlonkMenuDuplicate);
    command(edit, @"Select All", @"a", cmd, PlonkMenuSelectAll);

    NSMenu *view = submenu(bar, @"View");
    layers = command(view, @"Layers", @"", 0, PlonkMenuToggleLayers);
    inspector = command(view, @"Inspector", @"", 0, PlonkMenuToggleInspector);
    [view addItem:NSMenuItem.separatorItem];
    grid = command(view, @"Show Grid", @"", 0, PlonkMenuToggleGrid);
    snap = command(view, @"Snap to Grid", @"", 0, PlonkMenuToggleSnap);
    command(view, @"Reset View", @"", 0, PlonkMenuResetView);
    command(view, @"Customise Toolbar…", @"", 0, PlonkMenuCustomiseToolbar);
    command(view, @"Keyboard Shortcuts…", @"", 0, PlonkMenuKeyboardShortcuts);
    NSMenu *camera = [[NSMenu alloc] initWithTitle:@"Camera"];
    NSMenuItem *cameraItem = [[NSMenuItem alloc] initWithTitle:@"Camera" action:nil keyEquivalent:@""];
    cameraItem.submenu = camera;
    [view addItem:cameraItem];
    command(camera, @"Top", @"", 0, PlonkMenuViewTop);
    command(camera, @"Bottom", @"", 0, PlonkMenuViewBottom);
    command(camera, @"Front", @"", 0, PlonkMenuViewFront);
    command(camera, @"Back", @"", 0, PlonkMenuViewBack);
    command(camera, @"Left", @"", 0, PlonkMenuViewLeft);
    command(camera, @"Right", @"", 0, PlonkMenuViewRight);
    command(camera, @"Isometric", @"", 0, PlonkMenuViewIso);
    [camera addItem:NSMenuItem.separatorItem];
    command(camera, @"Flat (Orthographic)", @"", 0, PlonkMenuOrthographic);
    command(camera, @"Perspective", @"", 0, PlonkMenuPerspective);
    [view addItem:NSMenuItem.separatorItem];
    command(view, @"Animate", @"", 0, PlonkMenuAnimate);
    command(view, @"3D Print", @"", 0, PlonkMenuShowPrint);
    command(view, @"Motion Studio", @"", 0, PlonkMenuMotionStudio);
    command(view, @"Fit Check", @"", 0, PlonkMenuFitCheck);
    command(view, @"Enclosure Tools", @"", 0, PlonkMenuEnclosure);
    [view addItem:NSMenuItem.separatorItem];
    command(view, @"Calm Mode", @"", 0, PlonkMenuCalmMode);
    command(view, @"Reset Panel Layout", @"", 0, PlonkMenuResetPanels);
    NSMenu *detail = submenu(view, @"Detail");
    command(detail, @"Simple", @"", 0, PlonkMenuDetailSimple);
    command(detail, @"Full", @"", 0, PlonkMenuDetailFull);
    NSMenu *theme = submenu(view, @"Theme");
    command(theme, @"Dark", @"", 0, PlonkMenuThemeDark);
    command(theme, @"Light", @"", 0, PlonkMenuThemeLight);
    command(theme, @"Midnight Blue", @"", 0, PlonkMenuThemeMidnight);
    command(theme, @"Sakura", @"", 0, PlonkMenuThemeSakura);
    command(theme, @"Matcha", @"", 0, PlonkMenuThemeMatcha);
    command(theme, @"High Contrast", @"", 0, PlonkMenuThemeHighContrast);
    command(theme, @"Edit Theme…", @"", 0, PlonkMenuThemeCustom);
    opacity = command(view, @"Reduce Transparency", @"", 0, PlonkMenuToggleTransparency);
    NSMenu *engine = submenu(view, @"Geometry Engine");
    occt = command(engine, @"Open CASCADE for CAD Solids", @"", 0, PlonkMenuEngineOcct);
    plop = command(engine, @"Plop (Experimental)", @"", 0, PlonkMenuEnginePlop);
    standard(view, @"Enter Full Screen", @selector(toggleFullScreen:), @"f")
        .keyEquivalentModifierMask = cmd | NSEventModifierFlagControl;

    NSMenu *electronics = submenu(bar, @"Electronics");
    command(electronics, @"Schematic", @"", 0, PlonkMenuShowSchematic);
    command(electronics, @"Board Editor", @"", 0, PlonkMenuShowBoard);
    [electronics addItem:NSMenuItem.separatorItem];
    command(electronics, @"Back to 3D Design", @"", 0, PlonkMenuShowDesign);

    NSMenu *window = submenu(bar, @"Window");
    standard(window, @"Minimise", @selector(performMiniaturize:), @"m");
    standard(window, @"Zoom", @selector(performZoom:), @"");
    [window addItem:NSMenuItem.separatorItem];
    standard(window, @"Bring All to Front", @selector(arrangeInFront:), @"");
    NSApp.windowsMenu = window;

    NSMenu *help = submenu(bar, @"Help");
    command(help, @"Search Commands…", @"k", cmd, PlonkMenuCommandPalette);
    command(help, @"What's New", @"", 0, PlonkMenuWhatsNew);
    command(help, @"Roadmap", @"", 0, PlonkMenuRoadmap);
    NSApp.helpMenu = help;
    NSApp.mainMenu = bar;
}

void cascade_update_menu(unsigned state) {
    undo.enabled = (state & 1) != 0;
    redo.enabled = (state & 2) != 0;
    NSMenuItem *toggles[] = {layers, inspector, grid, snap, opacity, occt, plop};
    for (unsigned i = 0; i < 7; i++) {
        toggles[i].state = state & (1u << (i + 2)) ? NSControlStateValueOn : NSControlStateValueOff;
    }
}

bool cascade_system_reduce_transparency(void) {
    return NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceTransparency;
}
