import AppKit
import Carbon
import SwiftUI

@main
struct FlashFindApp {
  static func main() {
    let app = NSApplication.shared
    let delegate = AppDelegate()
    app.delegate = delegate
    app.setActivationPolicy(.regular)
    withExtendedLifetime(delegate) { app.run() }
  }
}

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate, NSWindowDelegate {
  private var window: NSWindow?
  private var statusItem: NSStatusItem?
  private var viewModel: EngineViewModel?
  private var hotKeyRef: EventHotKeyRef?
  private static weak var sharedDelegate: AppDelegate?

  func applicationDidFinishLaunching(_ notification: Notification) {
    AppDelegate.sharedDelegate = self

    #if VERIFY
      Smoke.run()
    #else
      let vm = EngineViewModel()
      self.viewModel = vm

      let contentView = ContentView(vm: vm)
      let hosting = NSHostingView(rootView: contentView)

      let win = NSWindow(
        contentRect: NSRect(x: 0, y: 0, width: 980, height: 620),
        styleMask: [.titled, .closable, .miniaturizable, .resizable],
        backing: .buffered,
        defer: false
      )
      win.delegate = self
      win.title = "FlashFind"
      win.center()
      win.setFrameAutosaveName("FlashFindMainWindow")
      win.contentView = hosting
      win.isReleasedWhenClosed = false
      win.makeKeyAndOrderFront(nil)
      self.window = win

      let main = NSMenu()
      let appItem = NSMenuItem()
      main.addItem(appItem)
      let appMenu = NSMenu()
      appItem.submenu = appMenu
      let settings = appMenu.addItem(
        withTitle: "设置…", action: #selector(showSettings), keyEquivalent: ",")
      settings.target = self
      let updates = appMenu.addItem(
        withTitle: "检查更新…", action: #selector(checkUpdates), keyEquivalent: "")
      updates.target = self
      UpdateChecker.shared.configure()
      appMenu.addItem(.separator())
      appMenu.addItem(
        withTitle: "隐藏 FlashFind", action: #selector(NSApplication.hide(_:)), keyEquivalent: "h")
      appMenu.addItem(
        withTitle: "退出 FlashFind", action: #selector(NSApplication.terminate(_:)),
        keyEquivalent: "q")
      let edit = NSMenuItem()
      main.addItem(edit)
      let editMenu = NSMenu(title: "编辑")
      edit.submenu = editMenu
      for (name, action, key) in [
        ("撤销", "undo:", "z"), ("剪切", "cut:", "x"), ("复制", "copy:", "c"), ("粘贴", "paste:", "v"),
        ("全选", "selectAll:", "a"),
      ] {
        editMenu.addItem(withTitle: name, action: Selector(action), keyEquivalent: key)
      }
      let windowItem = NSMenuItem()
      main.addItem(windowItem)
      let windowMenu = NSMenu(title: "窗口")
      windowItem.submenu = windowMenu
      windowMenu.addItem(
        withTitle: "关闭", action: #selector(NSWindow.performClose(_:)), keyEquivalent: "w")
      NSApp.mainMenu = main
      setupStatusBar()
      registerGlobalHotKey()
      NSApp.activate(ignoringOtherApps: true)
    #endif
  }

  @objc func checkUpdates() {
    showMainWindow()
    UpdateChecker.shared.check(manual: true)
  }
  @objc func showSettings() {
    showMainWindow()
    viewModel?.settings = true
  }

  func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool
  {
    showMainWindow()
    return true
  }

  private func setupStatusBar() {
    let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
    if let btn = item.button {
      btn.image = NSImage(
        systemSymbolName: "magnifyingglass", accessibilityDescription: "FlashFind")
    }
    let menu = NSMenu()
    menu.addItem(
      NSMenuItem(
        title: "显示或隐藏 FlashFind (⌥Space)", action: #selector(toggleMainWindow), keyEquivalent: ""))
    menu.items.first?.target = self
    menu.addItem(withTitle: "检查更新…", action: #selector(checkUpdates), keyEquivalent: "").target =
      self
    menu.addItem(.separator())
    menu.addItem(
      NSMenuItem(
        title: "退出 FlashFind", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q"))
    item.menu = menu
    self.statusItem = item
  }

  @objc func toggleMainWindow() {
    guard let win = window else { return }
    if win.isVisible && NSApp.isActive {
      viewModel?.setSuspended(true)
      win.orderOut(nil)
    } else {
      showMainWindow()
    }
  }

  func windowWillClose(_ notification: Notification) { viewModel?.setSuspended(true) }
  func windowDidMiniaturize(_ notification: Notification) { viewModel?.setSuspended(true) }
  func windowDidDeminiaturize(_ notification: Notification) { viewModel?.setSuspended(false) }
  func applicationDidHide(_ notification: Notification) { viewModel?.setSuspended(true) }
  func applicationDidUnhide(_ notification: Notification) { viewModel?.setSuspended(false) }
  func showMainWindow() {
    viewModel?.setSuspended(false)
    guard let win = window else { return }
    win.makeKeyAndOrderFront(nil)
    NSApp.activate(ignoringOtherApps: true)
    NotificationCenter.default.post(name: .focusSearchField, object: nil)
  }

  /// Register global Option+Space hotkey via Carbon Event Manager.
  private func registerGlobalHotKey() {
    var eventType = EventTypeSpec(
      eventClass: OSType(kEventClassKeyboard),
      eventKind: UInt32(kEventHotKeyPressed)
    )

    InstallEventHandler(
      GetApplicationEventTarget(),
      { _, _, _ -> OSStatus in
        DispatchQueue.main.async {
          AppDelegate.sharedDelegate?.toggleMainWindow()
        }
        return noErr
      },
      1,
      &eventType,
      nil,
      nil
    )

    let hotKeyID = EventHotKeyID(signature: OSType(0x4556_5253), id: 1)  // 'EVRS'
    RegisterEventHotKey(
      UInt32(kVK_Space),
      UInt32(optionKey),
      hotKeyID,
      GetApplicationEventTarget(),
      0,
      &hotKeyRef
    )
  }
}
