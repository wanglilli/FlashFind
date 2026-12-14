import AppKit
import Combine
import Darwin
import SwiftUI

@MainActor enum Smoke {
  struct Failure: Error { var label: String }
  static func wait(_ label: String, _ predicate: () -> Bool) async throws {
    for _ in 0..<250 {
      if predicate() {
        print("PASS", label)
        return
      }
      try await Task.sleep(nanoseconds: 40_000_000)
    }
    throw Failure(label: label)
  }
  static func memory(_ label: String) {
    var info = task_vm_info_data_t()
    var n = mach_msg_type_number_t(MemoryLayout.size(ofValue: info) / 4)
    let result = withUnsafeMutablePointer(to: &info) { ptr in
      ptr.withMemoryRebound(to: integer_t.self, capacity: Int(n)) {
        task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &n)
      }
    }
    precondition(result == KERN_SUCCESS)
    print(
      String(
        format: "%@ rss=%.2f peakRSS=%.2f footprint=%.2f MiB", label,
        Double(info.resident_size) / 1_048_576, Double(info.resident_size_peak) / 1_048_576,
        Double(info.phys_footprint) / 1_048_576))
  }
  static func run() {
    Task { @MainActor in
      do {
        try await verify()
        exit(0)
      } catch {
        print("FAIL", error)
        exit(1)
      }
    }
  }
  static func verify() async throws {
    if CommandLine.arguments.contains("--live") {
      try await liveTest()
      return
    }
    try FileManager.default.createDirectory(
      atPath: "benchmarks/0.4", withIntermediateDirectories: true)
    let release = GitHubRelease(
      tag_name: "v0.10.0", draft: false, prerelease: false,
      assets: [.init(name: "FlashFind-0.10.0-arm64.dmg")])
    guard try release.newer(than: "0.4.0"), try !release.newer(than: "0.10.0"),
      release.installer?.host == "github.com", GitHubRelease.version("v0.4.1-rc") == nil,
      GitHubRelease.version("../") == nil
    else { throw Failure(label: "version comparison") }
    print("PASS version ordering, malformed tags, stable asset")
    let url = URL(fileURLWithPath: CommandLine.arguments[1])
    let vm = EngineViewModel(directory: url.deletingLastPathComponent(), sample: url)
    let host = NSHostingView(rootView: ContentView(vm: vm))
    let win = NSWindow(
      contentRect: NSRect(x: 0, y: 0, width: 980, height: 620),
      styleMask: [.titled, .closable, .resizable], backing: .buffered, defer: false)
    win.contentView = host
    win.title = "FlashFind · 测试"
    win.isReleasedWhenClosed = false
    win.orderBack(nil)
    try await wait("all 1001000") { vm.total == 1_001_000 && vm.hits.count == 50 }
    vm.query = "合同"
    try await wait("CJK 99999") { vm.total == 99999 && vm.hits.count == 50 }
    let first = Set(vm.hits.map(\.id))
    vm.search(page: 50)
    try await wait("second page") {
      vm.offset == 50 && vm.total == 99999 && vm.hits.count == 50
        && first.isDisjoint(with: vm.hits.map(\.id))
    }
    try await Task.sleep(nanoseconds: 250_000_000)
    func findTable(_ view: NSView) -> NSTableView? {
      if let t = view as? NSTableView { return t }
      for child in view.subviews { if let t = findTable(child) { return t } }
      return nil
    }
    guard let table = findTable(host),
      table.tableColumns.allSatisfy({ $0.sortDescriptorPrototype != nil })
    else { throw Failure(label: "native column headers") }
    for key in ["size", "date", "path", "name"] {
      for reverse in [true, false] {
        table.sortDescriptors = [NSSortDescriptor(key: key, ascending: !reverse)]
        try await wait("header " + key + " descending " + String(reverse)) {
          vm.sortKey == key && vm.descending == reverse && vm.offset == 0 && vm.total == 99999
        }
      }
    }
    for q in ["文", "a", "abc", "report", "00012345"] { vm.query = q }
    try await wait("latest wins") {
      vm.total == 1 && vm.hits.first?.name.contains("00012345") == true
    }
    vm.query = "ext:mov;mp4 size:>1gb"
    try await wait("no large movies") { vm.total == 0 }
    vm.query = "合同"
    try await wait("back to CJK") { vm.total == 99999 }
    try await Task.sleep(nanoseconds: 300_000_000)
    memory("active")
    try await Task.sleep(nanoseconds: 16_000_000_000)
    memory("idle16s")
    vm.query = "ext:pdf"
    try await wait("reopen") { vm.total != nil && vm.total! > 0 && vm.hits.count == 50 }
    vm.query = "合同"
    try await wait("preview") { vm.total == 99999 }
    try await Task.sleep(nanoseconds: 200_000_000)
    host.layoutSubtreeIfNeeded()
    if let rep = host.bitmapImageRepForCachingDisplay(in: host.bounds) {
      host.cacheDisplay(in: host.bounds, to: rep)
      try rep.representation(using: .png, properties: [:])?.write(
        to: URL(fileURLWithPath: "benchmarks/0.4/search.png"))
    }
    vm.query = ""
    try await wait("clean status bar") {
      vm.total == 1_001_000 && !vm.showIndexSize && !vm.showTiming
    }
    try await Task.sleep(nanoseconds: 250_000_000)
    host.layoutSubtreeIfNeeded()
    if let rep = host.bitmapImageRepForCachingDisplay(in: host.bounds) {
      host.cacheDisplay(in: host.bounds, to: rep)
      try rep.representation(using: .png, properties: [:])?.write(
        to: URL(fileURLWithPath: "benchmarks/0.4/empty.png"))
    }
    // Public product image uses an explicitly fictional list. No personal paths.
    vm.setSuspended(true)
    vm.query = "设计"
    vm.sortKey = "date"
    vm.descending = true
    let files = [
      "产品设计规范.pdf", "设计评审 · 会议纪要.md", "桌面端设计稿.sketch", "图标设计.png", "交互设计说明.pdf", "设计系统.fig",
      "首页设计提案.key", "设计资源清单.xlsx", "设计概念 02.jpg", "设计参考.zip", "工作台设计.png", "设计交付清单.pdf", "设计原型.mov",
      "设计验收记录.md", "设计需求.docx", "海报设计.ai", "设计周报.pdf", "设计趋势研究.pages", "设计参考 01.png", "设计备份.zip",
    ]
    vm.hits = files.enumerated().map { idx, name in
      let folder = [
        "~/Documents/Studio", "~/Documents/Notes", "/Volumes/Atlas/Projects", "~/Pictures/Icons",
      ][idx % 4]
      let hit = SearchHitItem.Hit(
        name: name, path: folder + "/" + name, directory: false,
        size: UInt64((idx * 1_717_433 + 4_256_791) % 11_934_020),
        mtime: Int64(1_796_994_840 - idx * 107273))
      return SearchHitItem(source: "demo", offline: false, hit: hit)
    }
    vm.total = files.count
    vm.indexed = files.count
    vm.elapsed = 0
    win.setContentSize(NSSize(width: 980, height: 550))
    try await Task.sleep(nanoseconds: 400_000_000)
    host.layoutSubtreeIfNeeded()
    if let rep = host.bitmapImageRepForCachingDisplay(in: host.bounds) {
      host.cacheDisplay(in: host.bounds, to: rep)
      try rep.representation(using: .png, properties: [:])?.write(
        to: URL(fileURLWithPath: "docs/preview.png"))
    }
    win.orderOut(nil)
    try await liveTest()
    try await liveTest(temporary: true)
  }
  static func liveTest(temporary: Bool = false) async throws {
    let fm = FileManager.default
    let root =
      (temporary
      ? fm.temporaryDirectory
      : URL(fileURLWithPath: fm.currentDirectoryPath).appendingPathComponent("target"))
      .appendingPathComponent(UUID().uuidString).resolvingSymlinksInPath()
    let data = root.appendingPathComponent("files")
    try fm.createDirectory(at: data, withIntermediateDirectories: true)
    defer { try? fm.removeItem(at: root) }
    try Data().write(to: data.appendingPathComponent("a.txt"))
    let live = EngineViewModel(directory: root.appendingPathComponent("cache"))
    live.add(data)
    try await wait("live build") { live.busy.isEmpty && live.total == 1 }
    print("watch", live.locations[0].root, live.errors)
    let original = live.locations[0].token
    let p = Process()
    p.executableURL = URL(fileURLWithPath: "/usr/bin/touch")
    p.arguments = [data.appendingPathComponent("b.txt").path]
    try p.run()
    try await wait(temporary ? "temporary file create" : "FSEvents file create") {
      live.total == 2 && live.busy.isEmpty
    }
    try await wait("incremental patch") { live.locations[0].token == original }
    let rename = Process()
    rename.executableURL = URL(fileURLWithPath: "/bin/mv")
    rename.arguments = ["b.txt", "renamed.pdf"].map { data.appendingPathComponent($0).path }
    try rename.run()
    try await wait("incremental rename") {
      live.locations[0].token == original && live.total == 2
        && live.hits.map(\.name) == ["a.txt", "renamed.pdf"]
    }
    if temporary {
      print("PASS temporary folder")
      live.remove(live.locations[0].id)
      return
    }
    try await burst(live, data, original)
    var s = live.locations[0]
    s.keep = true
    live.edit(s, rebuild: false)
    let hidden = root.appendingPathComponent("away")
    try fm.moveItem(at: data, to: hidden)
    live.reconcile()
    try await wait("offline") { live.hits.count == 2 && live.hits.allSatisfy { $0.offline } }
    live.config.offline = false
    live.search()
    try await wait("hide offline") { live.total == 0 }
    try fm.moveItem(at: hidden, to: data)
    live.reconcile()
    try await wait("reconnected") {
      live.busy.isEmpty && live.total == 2 && live.hits.allSatisfy { !$0.offline }
    }
    live.remove(s.id)
    try await wait("remove source") { live.total == 0 && fm.fileExists(atPath: data.path) }
  }

  static func burst(_ live: EngineViewModel, _ data: URL, _ original: String?) async throws {
    var bag = Set<AnyCancellable>()
    var blanks = 0
    var spinners = 0
    var retimed = 0
    var rebuilds = 0
    live.$total.dropFirst().sink { if $0 == nil { blanks += 1 } }.store(in: &bag)
    live.$loading.dropFirst().sink { if $0 { spinners += 1 } }.store(in: &bag)
    live.$elapsed.dropFirst().sink { _ in retimed += 1 }.store(in: &bag)
    live.$busy.dropFirst().sink { if !$0.isEmpty { rebuilds += 1 } }.store(in: &bag)
    let initial = live.quietQueries
    for _ in 0..<5 { live.reconcile(notification: true) }
    guard blanks + spinners + retimed + rebuilds == 0 else {
      throw Failure(label: "unrelated volume events")
    }
    print("PASS unrelated volume notifications")
    let tree = data.appendingPathComponent("batch")
    let mk = Process()
    mk.executableURL = URL(fileURLWithPath: "/bin/mkdir")
    mk.arguments = [tree.path]
    try mk.run()
    try await wait("folder creation") { live.total == 3 }
    let files = (0..<200).map { tree.appendingPathComponent("item-\($0).txt").path }
    for i in 0..<10 {
      let p = Process()
      p.executableURL = URL(fileURLWithPath: "/usr/bin/touch")
      p.arguments = Array(files[(20 * i)..<(20 * i + 20)])
      try p.run()
      try await Task.sleep(nanoseconds: 120_000_000)
    }
    try await wait("200 new files") { live.total == 203 }
    let mv = Process()
    mv.executableURL = URL(fileURLWithPath: "/bin/mv")
    mv.arguments = [
      tree.path, data.deletingLastPathComponent().appendingPathComponent("moved").path,
    ]
    try mv.run()
    try await wait("folder moved away") { live.total == 2 }
    let quiet = live.quietQueries - initial
    print(
      "BURST quietQueries", quiet, "blanks", blanks, "spinners", spinners, "retimed", retimed,
      "rebuilds", rebuilds)
    guard
      !bag.isEmpty && blanks + spinners + retimed + rebuilds == 0
        && live.locations[0].token == original && quiet <= 6
    else {
      throw Failure(label: "unstable status")
    }
    bag.removeAll()
    live.query = "renamed"
    try await wait("filtered") { live.total == 1 }
    let previous = live.elapsed
    let extra = Process()
    extra.executableURL = URL(fileURLWithPath: "/usr/bin/touch")
    extra.arguments = [data.appendingPathComponent("renamed-2.pdf").path]
    try extra.run()
    try await wait("live filter timing preserved") { live.total == 2 && live.elapsed == previous }
    let move = Process()
    move.executableURL = URL(fileURLWithPath: "/bin/mv")
    move.arguments = [
      extra.arguments![0],
      data.deletingLastPathComponent().appendingPathComponent("extra.pdf").path,
    ]
    try move.run()
    try await wait("filter removes obsolete file") { live.total == 1 && live.elapsed == previous }
    live.query = ""
    try await wait("restored") { live.total == 2 }
  }
}
