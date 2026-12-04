#import <AppKit/AppKit.h>

extern void cascade_menu_action(int tag);

@interface CascadeMenuTarget : NSObject
@end

@implementation CascadeMenuTarget
- (void)choose:(NSMenuItem *)item { cascade_menu_action((int)item.tag); }
@end

static CascadeMenuTarget *target;
static NSMenuItem *undo, *redo, *layers, *inspector, *grid, *snap, *opacity;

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
                           NSEventModifierFlags modifiers, int tag) {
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
    standard(app, @"Quit Plonk", @selector(terminate:), @"q");

    NSMenu *file = submenu(bar, @"File");
    command(file, @"Open…", @"o", cmd, 1);
    standard(file, @"Close Window", @selector(performClose:), @"w");
    [file addItem:NSMenuItem.separatorItem];
    command(file, @"Save", @"s", cmd, 2);
    command(file, @"Save As…", @"s", cmd | shift, 3);
    command(file, @"Save Version…", @"s", cmd | NSEventModifierFlagOption, 24);
    [file addItem:NSMenuItem.separatorItem];
    command(file, @"Import STEP…", @"", 0, 4);
    command(file, @"Import Scan…", @"", 0, 26);
    NSMenu *export = submenu(file, @"Export");
    command(export, @"STL…", @"", 0, 5);
    command(export, @"3MF…", @"", 0, 27);
    command(export, @"Render PNG…", @"", 0, 29);
    command(export, @"STEP…", @"", 0, 6);
    command(export, @"USDZ for iPhone AR…", @"", 0, 22);
    [export addItem:NSMenuItem.separatorItem];
    command(export, @"Open in Cura", @"", 0, 16);
    command(export, @"Slice & Export…", @"", 0, 17);

    NSMenu *edit = submenu(bar, @"Edit");
    edit.autoenablesItems = NO;
    undo = command(edit, @"Undo", @"z", cmd, 7);
    redo = command(edit, @"Redo", @"z", cmd | shift, 8);
    [edit addItem:NSMenuItem.separatorItem];
    command(edit, @"Duplicate", @"d", cmd, 23);
    command(edit, @"Select All", @"a", cmd, 25);

    NSMenu *view = submenu(bar, @"View");
    layers = command(view, @"Layers Sidebar", @"", 0, 9);
    inspector = command(view, @"Inspector", @"", 0, 10);
    [view addItem:NSMenuItem.separatorItem];
    grid = command(view, @"Show Grid", @"", 0, 11);
    snap = command(view, @"Snap to Grid", @"", 0, 12);
    command(view, @"Reset View", @"", 0, 13);
    command(view, @"Customise Toolbar…", @"", 0, 28);
    NSMenu *camera = [[NSMenu alloc] initWithTitle:@"Camera"];
    NSMenuItem *cameraItem = [[NSMenuItem alloc] initWithTitle:@"Camera" action:nil keyEquivalent:@""];
    cameraItem.submenu = camera;
    [view addItem:cameraItem];
    command(camera, @"Top", @"", 0, 30);
    command(camera, @"Bottom", @"", 0, 31);
    command(camera, @"Front", @"", 0, 32);
    command(camera, @"Back", @"", 0, 33);
    command(camera, @"Left", @"", 0, 34);
    command(camera, @"Right", @"", 0, 35);
    command(camera, @"Isometric", @"", 0, 36);
    [camera addItem:NSMenuItem.separatorItem];
    command(camera, @"Flat (Orthographic)", @"", 0, 37);
    command(camera, @"Perspective", @"", 0, 38);
    [view addItem:NSMenuItem.separatorItem];
    command(view, @"Animate", @"", 0, 21);
    command(view, @"Motion Studio", @"", 0, 18);
    command(view, @"Fit Check", @"", 0, 19);
    command(view, @"Enclosure Tools", @"", 0, 20);
    [view addItem:NSMenuItem.separatorItem];
    NSMenu *theme = submenu(view, @"Theme");
    NSArray *themes = @[@"Dark", @"Light", @"Midnight blue", @"Sakura", @"Matcha", @"High contrast", @"Custom…"];
    for (NSUInteger i = 0; i < themes.count; ++i) command(theme, themes[i], @"", 0, 40 + (int)i);
    opacity = command(view, @"Reduce Transparency", @"", 0, 14);
    standard(view, @"Enter Full Screen", @selector(toggleFullScreen:), @"f")
        .keyEquivalentModifierMask = cmd | NSEventModifierFlagControl;

    NSMenu *electronics = submenu(bar, @"Electronics");
    command(electronics, @"Schematic", @"", 0, 80);
    command(electronics, @"Board Editor", @"", 0, 81);
    [electronics addItem:NSMenuItem.separatorItem];
    command(electronics, @"3D Design", @"", 0, 82);

    NSMenu *window = submenu(bar, @"Window");
    standard(window, @"Minimise", @selector(performMiniaturize:), @"m");
    standard(window, @"Zoom", @selector(performZoom:), @"");
    [window addItem:NSMenuItem.separatorItem];
    standard(window, @"Bring All to Front", @selector(arrangeInFront:), @"");
    NSApp.windowsMenu = window;

    NSMenu *help = submenu(bar, @"Help");
    command(help, @"Search Commands…", @"k", cmd, 15);
    NSApp.helpMenu = help;
    NSApp.mainMenu = bar;
}

void cascade_update_menu(unsigned state) {
    undo.enabled = (state & 1) != 0;
    redo.enabled = (state & 2) != 0;
    NSMenuItem *toggles[] = {layers, inspector, grid, snap, opacity};
    for (unsigned i = 0; i < 5; i++) {
        toggles[i].state = state & (1u << (i + 2)) ? NSControlStateValueOn : NSControlStateValueOff;
    }
}

bool cascade_system_reduce_transparency(void) {
    return NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceTransparency;
}
