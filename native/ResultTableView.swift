import AppKit
import Quartz
import SwiftUI
import UniformTypeIdentifiers

// These fixed-height cells only have a label and (optionally) a 16pt icon.
private final class ResultCell: NSTableCellView {
  override func layout() {
    super.layout()
    let x: CGFloat = imageView == nil ? 4 : 26
    imageView?.frame = NSRect(x: 4, y: floor((bounds.height - 16) / 2), width: 16, height: 16)
    textField?.frame = NSRect(
      x: x, y: floor((bounds.height - 16) / 2), width: max(0, bounds.width - x - 4), height: 16)
  }
}

/// Native AppKit NSTableView wrapped for SwiftUI:
/// - Virtualized rows
/// - Native macOS file icons
/// - Drag & drop out to Finder / any app
/// - QuickLook preview via Space key
/// - Right-click context menu & keyboard shortcuts
struct ResultTableView: NSViewRepresentable {
  let hits: [SearchHitItem]
  let presentation: Int
  let sortKey: String
  let descending: Bool
  let onSort: (String, Bool) -> Void
  let onOpen: (SearchHitItem) -> Void
  let onReveal: (SearchHitItem) -> Void
  let onCopyPath: (SearchHitItem) -> Void
  let onCopyName: (SearchHitItem) -> Void

  func makeCoordinator() -> Coordinator {
    Coordinator(self)
  }

  func makeNSView(context: Context) -> NSScrollView {
    let scrollView = NSScrollView()
    scrollView.hasVerticalScroller = true
    scrollView.hasHorizontalScroller = true
    scrollView.autohidesScrollers = true
    scrollView.borderType = .noBorder

    let table = EvTableView()
    table.coordinator = context.coordinator
    table.usesAlternatingRowBackgroundColors = true
    table.rowHeight = 22
    table.intercellSpacing = NSSize(width: 8, height: 1)
    table.columnAutoresizingStyle = .uniformColumnAutoresizingStyle
    table.allowsMultipleSelection = false
    table.allowsColumnReordering = true
    table.allowsColumnResizing = true
    table.focusRingType = .none
    table.style = .plain

    let nameCol = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("name"))
    nameCol.title = "名称"
    nameCol.width = 280
    nameCol.minWidth = 140
    table.addTableColumn(nameCol)

    let pathCol = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("path"))
    pathCol.title = "所在目录"
    pathCol.width = 420
    pathCol.minWidth = 180
    table.addTableColumn(pathCol)

    let sizeCol = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("size"))
    sizeCol.title = "大小"
    sizeCol.width = 86
    sizeCol.minWidth = 60
    table.addTableColumn(sizeCol)

    let dateCol = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("date"))
    dateCol.title = "修改时间"
    dateCol.width = 145
    dateCol.minWidth = 110
    table.addTableColumn(dateCol)

    for col in table.tableColumns {
      let key = col.identifier.rawValue
      col.sortDescriptorPrototype = NSSortDescriptor(
        key: key, ascending: key == "name" || key == "path")
    }
    table.sortDescriptors = [NSSortDescriptor(key: sortKey, ascending: !descending)]
    table.delegate = context.coordinator
    table.dataSource = context.coordinator
    table.target = context.coordinator
    table.doubleAction = #selector(Coordinator.handleDoubleClick(_:))
    table.setDraggingSourceOperationMask(.copy, forLocal: false)

    let menu = NSMenu()
    menu.delegate = context.coordinator
    table.menu = menu

    NotificationCenter.default.addObserver(
      table, selector: #selector(EvTableView.focusResults), name: .focusResults, object: nil)
    scrollView.documentView = table
    context.coordinator.tableView = table
    return scrollView
  }

  func updateNSView(_ nsView: NSScrollView, context: Context) {
    let model = context.coordinator
    let quiet = model.parent.presentation == presentation
    model.parent = self
    guard let table = model.tableView else { return }
    if table.sortDescriptors.first?.key != sortKey
      || table.sortDescriptors.first?.ascending != (!descending)
    {
      table.sortDescriptors = [NSSortDescriptor(key: sortKey, ascending: !descending)]
    }
    guard model.hits != hits else { return }
    let selected = quiet ? model.selectedItem()?.id : nil
    let origin = nsView.contentView.bounds.origin
    let old = model.hits
    model.hits = hits
    if quiet && old.count == hits.count {
      let changed = IndexSet(hits.indices.filter { old[$0] != hits[$0] })
      table.reloadData(
        forRowIndexes: changed, columnIndexes: IndexSet(integersIn: 0..<table.numberOfColumns))
    } else {
      table.reloadData()
    }
    if let selected, let i = hits.firstIndex(where: { $0.id == selected }) {
      table.selectRowIndexes(IndexSet(integer: i), byExtendingSelection: false)
    } else {
      table.deselectAll(nil)
    }
    if quiet {
      nsView.contentView.scroll(to: origin)
    } else if !hits.isEmpty {
      table.scrollRowToVisible(0)
    }

  }

  final class Coordinator: NSObject, NSTableViewDataSource, NSTableViewDelegate, NSMenuDelegate,
    QLPreviewPanelDataSource, QLPreviewPanelDelegate
  {
    var parent: ResultTableView
    var hits: [SearchHitItem] = []
    weak var tableView: NSTableView?
    private var previewURL: URL?
    private lazy var offlineFolder = NSImage(
      systemSymbolName: "folder", accessibilityDescription: nil)
    private lazy var offlineFile = NSImage(systemSymbolName: "doc", accessibilityDescription: nil)
    private var extIconCache: [String: NSImage] = [:]
    private lazy var folderIcon: NSImage = {
      let img = NSWorkspace.shared.icon(for: .folder)
      img.size = NSSize(width: 16, height: 16)
      return img
    }()
    private lazy var genericFileIcon: NSImage = {
      let img = NSWorkspace.shared.icon(for: .data)
      img.size = NSSize(width: 16, height: 16)
      return img
    }()

    private func cachedIcon(for item: SearchHitItem) -> NSImage {
      if item.isDir {
        return folderIcon
      }
      let ext = (item.name as NSString).pathExtension.lowercased()
      if ext.isEmpty {
        return genericFileIcon
      }
      if let cached = extIconCache[ext] {
        return cached
      }
      let img: NSImage
      if let ut = UTType(filenameExtension: ext) {
        img = NSWorkspace.shared.icon(for: ut)
      } else {
        img = genericFileIcon
      }
      img.size = NSSize(width: 16, height: 16)
      if extIconCache.count < 64 {
        extIconCache[ext] = img
      }
      return img
    }

    private static let dateFormatter: DateFormatter = {
      let df = DateFormatter()
      df.dateFormat = "yyyy-MM-dd HH:mm"
      return df
    }()

    private static let byteFormatter: ByteCountFormatter = {
      let bf = ByteCountFormatter()
      bf.countStyle = .file
      return bf
    }()

    init(_ parent: ResultTableView) {
      self.parent = parent
      self.hits = parent.hits
    }

    func tableView(
      _ tableView: NSTableView, sortDescriptorsDidChange oldDescriptors: [NSSortDescriptor]
    ) {
      guard let sort = tableView.sortDescriptors.first, let key = sort.key else { return }
      if key != parent.sortKey || sort.ascending == parent.descending {
        parent.onSort(key, !sort.ascending)
      }
    }
    func numberOfRows(in tableView: NSTableView) -> Int {
      hits.count
    }

    func tableView(_ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int)
      -> NSView?
    {
      guard row >= 0, row < hits.count, let colId = tableColumn?.identifier.rawValue else {
        return nil
      }
      let item = hits[row]

      if colId == "name" {
        let id = NSUserInterfaceItemIdentifier("NameCell")
        let cell =
          (tableView.makeView(withIdentifier: id, owner: self) as? NSTableCellView)
          ?? {
            let c = ResultCell()
            c.identifier = id
            let iv = NSImageView()
            iv.imageScaling = .scaleProportionallyDown
            let tf = NSTextField(labelWithString: "")
            tf.lineBreakMode = .byTruncatingTail
            tf.font = .systemFont(ofSize: 12.5)
            c.addSubview(iv)
            c.addSubview(tf)
            c.imageView = iv
            c.textField = tf
            return c
          }()

        let display = item.isOffline ? "\(item.name) [离线]" : item.name
        cell.textField?.stringValue = display
        cell.textField?.textColor = item.isOffline ? .secondaryLabelColor : .labelColor
        if item.isOffline {
          cell.imageView?.image = item.isDir ? offlineFolder : offlineFile
        } else {
          cell.imageView?.image = cachedIcon(for: item)
        }
        return cell
      }

      let id = NSUserInterfaceItemIdentifier("TextCell_\(colId)")
      let cell =
        (tableView.makeView(withIdentifier: id, owner: self) as? NSTableCellView)
        ?? {
          let c = ResultCell()
          c.identifier = id
          let tf = NSTextField(labelWithString: "")
          tf.lineBreakMode = .byTruncatingMiddle
          tf.font = .monospacedDigitSystemFont(ofSize: 12, weight: .regular)
          if colId == "size" {
            tf.alignment = .right
          }
          c.addSubview(tf)
          c.textField = tf
          return c
        }()

      cell.textField?.textColor = item.isOffline ? .tertiaryLabelColor : .secondaryLabelColor
      switch colId {
      case "path":
        cell.textField?.stringValue = item.parentPath
      case "size":
        cell.textField?.stringValue =
          item.isDir
          ? ""
          : item.size == 0
            ? "0 B" : Self.byteFormatter.string(fromByteCount: Int64(clamping: item.size))
      case "date":
        if item.mtime > 0 {
          let dt = Date(timeIntervalSince1970: TimeInterval(item.mtime))
          cell.textField?.stringValue = Self.dateFormatter.string(from: dt)
        } else {
          cell.textField?.stringValue = ""
        }
      default:
        break
      }
      return cell
    }

    // Native drag & drop out of the table into Finder / other apps
    func tableView(_ tableView: NSTableView, pasteboardWriterForRow row: Int) -> (
      any NSPasteboardWriting
    )? {
      guard row >= 0, row < hits.count else { return nil }
      let item = hits[row]
      guard !item.isOffline else { return nil }
      return URL(fileURLWithPath: item.fullPath) as NSURL
    }

    @objc func handleDoubleClick(_ sender: Any?) {
      guard let row = tableView?.clickedRow, row >= 0, row < hits.count else { return }
      parent.onOpen(hits[row])
    }

    func selectedItem() -> SearchHitItem? {
      guard let row = tableView?.selectedRow, row >= 0, row < hits.count else { return nil }
      return hits[row]
    }

    func toggleQuickLook() {
      guard let item = selectedItem(), !item.isOffline else { return }
      previewURL = URL(fileURLWithPath: item.fullPath)
      guard let panel = QLPreviewPanel.shared() else { return }
      if panel.isVisible {
        panel.orderOut(nil)
      } else {
        panel.dataSource = self
        panel.delegate = self
        panel.reloadData()
        panel.makeKeyAndOrderFront(nil)
      }
    }

    // MARK: - QLPreviewPanelDataSource
    func numberOfPreviewItems(in panel: QLPreviewPanel!) -> Int {
      previewURL == nil ? 0 : 1
    }

    func previewPanel(_ panel: QLPreviewPanel!, previewItemAt index: Int) -> (any QLPreviewItem)! {
      previewURL as NSURL?
    }

    // MARK: - Context Menu
    func menuNeedsUpdate(_ menu: NSMenu) {
      menu.removeAllItems()
      guard let table = tableView else { return }
      let row = table.clickedRow >= 0 ? table.clickedRow : table.selectedRow
      guard row >= 0, row < hits.count else { return }
      let item = hits[row]

      let openItem = NSMenuItem(title: "打开", action: #selector(menuOpen(_:)), keyEquivalent: "")
      openItem.target = self
      openItem.representedObject = item
      openItem.isEnabled = !item.isOffline
      menu.addItem(openItem)

      let revealItem = NSMenuItem(
        title: "在访达中显示", action: #selector(menuReveal(_:)), keyEquivalent: "")
      revealItem.target = self
      revealItem.representedObject = item
      revealItem.isEnabled = !item.isOffline
      menu.addItem(revealItem)

      let qlItem = NSMenuItem(
        title: "快速查看", action: #selector(menuQuickLook(_:)), keyEquivalent: "")
      qlItem.target = self
      qlItem.representedObject = item
      qlItem.isEnabled = !item.isOffline
      menu.addItem(qlItem)

      menu.addItem(.separator())

      let copyPathItem = NSMenuItem(
        title: "复制完整路径", action: #selector(menuCopyPath(_:)), keyEquivalent: "")
      copyPathItem.target = self
      copyPathItem.representedObject = item
      menu.addItem(copyPathItem)

      let copyNameItem = NSMenuItem(
        title: "复制文件名", action: #selector(menuCopyName(_:)), keyEquivalent: "")
      copyNameItem.target = self
      copyNameItem.representedObject = item
      menu.addItem(copyNameItem)
    }

    @objc private func menuOpen(_ sender: NSMenuItem) {
      if let item = sender.representedObject as? SearchHitItem { parent.onOpen(item) }
    }

    @objc private func menuReveal(_ sender: NSMenuItem) {
      if let item = sender.representedObject as? SearchHitItem { parent.onReveal(item) }
    }

    @objc private func menuQuickLook(_ sender: NSMenuItem) {
      if let item = sender.representedObject as? SearchHitItem, !item.isOffline {
        previewURL = URL(fileURLWithPath: item.fullPath)
        if let panel = QLPreviewPanel.shared() {
          panel.dataSource = self
          panel.delegate = self
          panel.reloadData()
          panel.makeKeyAndOrderFront(nil)
        }
      }
    }

    @objc private func menuCopyPath(_ sender: NSMenuItem) {
      if let item = sender.representedObject as? SearchHitItem { parent.onCopyPath(item) }
    }

    @objc private func menuCopyName(_ sender: NSMenuItem) {
      if let item = sender.representedObject as? SearchHitItem { parent.onCopyName(item) }
    }
  }
}

/// Custom NSTableView subclass adding Everything-style keyboard shortcuts:
/// Return (Open), Cmd+Return (Reveal in Finder), Space (QuickLook), Cmd+Shift+C (Copy Path).
final class EvTableView: NSTableView {
  @objc func focusResults() {
    guard numberOfRows > 0 else { return }
    window?.makeFirstResponder(self)
    selectRowIndexes(IndexSet(integer: 0), byExtendingSelection: false)
    scrollRowToVisible(0)
  }
  weak var coordinator: ResultTableView.Coordinator?

  override func keyDown(with event: NSEvent) {
    let mods = event.modifierFlags.intersection(.deviceIndependentFlagsMask)

    // Space -> QuickLook
    if event.keyCode == 49 && mods.isEmpty {
      coordinator?.toggleQuickLook()
      return
    }
    // Return / Enter
    if event.keyCode == 36 || event.keyCode == 76 {
      if let item = coordinator?.selectedItem() {
        if mods.contains(.command) {
          coordinator?.parent.onReveal(item)
        } else {
          coordinator?.parent.onOpen(item)
        }
        return
      }
    }
    // Cmd+Shift+C -> Copy Full Path
    if event.charactersIgnoringModifiers?.lowercased() == "c"
      && mods.contains(.command)
      && mods.contains(.shift)
    {
      if let item = coordinator?.selectedItem() {
        coordinator?.parent.onCopyPath(item)
        return
      }
    }

    super.keyDown(with: event)
  }
}
