import AppKit
import Combine
import Foundation

struct SearchHitItem: Identifiable, Hashable, Decodable {
  struct Hit: Decodable, Hashable {
    var name, path: String
    var directory: Bool
    var size: UInt64
    var mtime: Int64
  }
  var source: String
  var offline: Bool
  var hit: Hit
  var id: String { source + ":" + hit.path }
  var name: String { hit.name }
  var fullPath: String { hit.path }
  var parentPath: String { (hit.path as NSString).deletingLastPathComponent }
  var size: UInt64 { hit.size }
  var mtime: Int64 { hit.mtime }
  var isDir: Bool { hit.directory }
  var isOffline: Bool { offline }
}

struct Preset: Identifiable, Codable, Hashable {
  var id = UUID().uuidString
  var name, expression: String
  static let builtins = [
    Preset(id: "all", name: "全部类型", expression: ""),
    Preset(id: "folder", name: "文件夹", expression: "folder:"),
    Preset(
      id: "doc", name: "文档",
      expression: "ext:pdf;doc;docx;xls;xlsx;ppt;pptx;txt;md;pages;numbers;key"),
    Preset(
      id: "code", name: "源代码",
      expression: "ext:rs;ts;tsx;js;py;go;c;cpp;h;swift;java;kt;toml;json;yaml;sh"),
    Preset(id: "image", name: "图片", expression: "ext:jpg;jpeg;png;gif;heic;webp;svg;tiff;raw"),
    Preset(id: "video", name: "视频", expression: "ext:mov;mp4;avi;webm;mkv;m4v"),
    Preset(id: "audio", name: "音频", expression: "ext:mp3;m4a;wav;flac;ogg;opus"),
    Preset(id: "zip", name: "压缩包", expression: "ext:zip;rar;7z;tar;gz;dmg;pkg"),
  ]
}

struct Location: Identifiable, Codable, Hashable {
  var id = UUID().uuidString
  var root: String
  var volume: String?
  var relative: String?
  var enabled = true
  var keep = false
  var names = ""
  var prefixes = ""
  var hidden = false
  var token: String?
  var snapshotRoot: String?
  var updated: Date?
  var skipped = 0
  var count = 0
  var name: String { root == "/" ? "本机" : (root as NSString).lastPathComponent }
  var external: Bool { relative != nil }
  static func list(_ text: String) -> [String] {
    text.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter {
      !$0.isEmpty
    }
  }
  func rules(_ cache: URL) -> [String: Any] {
    var paths = Self.list(prefixes).map {
      URL(fileURLWithPath: $0, relativeTo: URL(fileURLWithPath: root, isDirectory: true))
        .standardizedFileURL.path
    }
    paths.append(cache.path)
    if root == "/" {
      paths += [
        "/dev", "/System/Volumes", "/Volumes", "/.vol", "/private/var/folders", "/private/var/vm",
      ]
    }
    return ["names": Self.list(names), "prefixes": paths, "hidden": hidden]
  }

}

struct Preferences: Codable {
  var locations: [Location] = []
  var presets: [Preset] = []
  var offline = true
}

struct Response: Decodable {
  var error: String?
  var hits: [SearchHitItem]?
  var total, indexed, count, skipped: Int?
  var ms: Double?
  var rebuild, changed: Bool?
}
enum Rust {
  static func request(_ args: [String: Any]) -> Response {
    do {
      let input = try JSONSerialization.data(withJSONObject: args)
      guard let p = String(decoding: input, as: UTF8.self).withCString({ ff_request($0) }) else {
        return Response(error: "搜索引擎没有返回结果")
      }
      defer { ff_free(p) }
      return try JSONDecoder().decode(Response.self, from: Data(bytes: p, count: strlen(p)))
    } catch { return Response(error: error.localizedDescription) }
  }
}

// Stale requests can be skipped before touching the index, including a queued count.
private final class Generation: @unchecked Sendable {
  private let lock = NSLock()
  private var current = 0
  func next() -> Int {
    lock.withLock {
      current += 1
      return current
    }
  }
  func matches(_ n: Int) -> Bool { lock.withLock { current == n } }
}

@MainActor
final class EngineViewModel: ObservableObject {
  @Published var sortKey = "name"
  @Published var descending = false
  func sortBy(_ key: String, descending reverse: Bool) {
    guard ["name", "size", "date", "path"].contains(key), sortKey != key || descending != reverse
    else { return }
    sortKey = key
    descending = reverse
    search()
  }
  @Published var query = "" { didSet { search() } }
  @Published var filter = "all" { didSet { search() } }
  @Published var scope = "all" { didSet { search() } }
  @Published var config = Preferences()
  @Published var hits: [SearchHitItem] = []
  @Published var total: Int?
  @Published var indexed = 0
  @Published var elapsed = 0.0
  @Published var offset = 0
  @Published var loading = false
  @Published var busy = Set<String>()
  @Published var online = Set<String>()
  @Published var errors = [String: String]()
  @Published var message = ""
  @Published var searchError = ""
  @Published var settings = false
  let pageSize = 50
  var presets: [Preset] { Preset.builtins + config.presets }
  var locations: [Location] { config.locations }
  let cache: URL
  private let readQueue = DispatchQueue(label: "FlashFind.query", qos: .userInitiated)
  private let buildQueue = DispatchQueue(label: "FlashFind.index", qos: .utility)
  private let generation = Generation()
  private var watchers = [String: Watch]()
  private var pendingTrees = [String: Set<String>]()
  private var pending = [String: Set<String>]()
  private var full = Set<String>()
  private var scheduled = Set<String>()
  private var tasks = [String: UUID]()
  private var observers = Set<AnyCancellable>()
  private var idle: DispatchWorkItem?
  private var ephemeral = false
  private var suspended = false
  private var resting = false
  private var updateQueued = false
  private var refreshNeeded = false
  private var manual = Set<String>()
  private var lastAutoScan = [String: TimeInterval]()
  private var delayedScan = [String: DispatchWorkItem]()
  private var lastRefresh = -Double.infinity
  private var uptime: TimeInterval { ProcessInfo.processInfo.systemUptime }
  private var unfiltered: Bool {
    query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && filter == "all"
  }
  var showTiming: Bool { !unfiltered && elapsed > 0 }
  var showIndexSize: Bool { indexed > 0 && !unfiltered }
  private(set) var presentation = 0
  #if VERIFY
    private(set) var quietQueries = 0
  #endif
  func setSuspended(_ value: Bool) {
    guard suspended != value else { return }
    suspended = value
    if value {
      _ = generation.next()
      idle?.cancel()
      readQueue.async { ff_idle() }
    } else {
      search(page: offset)
    }
  }
  private var configURL: URL { cache.appendingPathComponent("settings.json") }

  init(directory: URL? = nil, sample: URL? = nil) {
    cache =
      directory
      ?? FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
      .appendingPathComponent("FlashFind", isDirectory: true)
    if let sample {
      ephemeral = true
      var s = Location(root: "/Sample")
      s.token = sample.deletingPathExtension().lastPathComponent
      s.keep = true
      config.locations = [s]
      search()
      return
    }
    do {
      try FileManager.default.createDirectory(
        at: cache, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
      if FileManager.default.fileExists(atPath: configURL.path) {
        let loaded = try JSONDecoder().decode(Preferences.self, from: Data(contentsOf: configURL))
        guard
          loaded.locations.allSatisfy({ s in
            s.root.hasPrefix("/") && (s.token.map { UUID(uuidString: $0) != nil } ?? true)
          })
        else { throw CocoaError(.fileReadCorruptFile) }
        config = loaded
      }
    } catch {
      ephemeral = true
      message = "无法读取配置，已暂停写入 · \(error.localizedDescription)"
      return
    }
    for key in [
      NSWorkspace.didMountNotification, NSWorkspace.didUnmountNotification,
      NSWorkspace.didRenameVolumeNotification, NSWorkspace.didWakeNotification,
    ] {
      NSWorkspace.shared.notificationCenter.publisher(for: key).receive(on: DispatchQueue.main)
        .sink { [weak self] note in
          self?.reconcile(force: note.name == NSWorkspace.didWakeNotification, notification: true)
        }.store(in: &observers)
    }
    reconcile(force: true)
  }

  func save() {
    guard !ephemeral else { return }
    do { try JSONEncoder().encode(config).write(to: configURL, options: .atomic) } catch {
      message = "配置保存失败 · \(error.localizedDescription)"
    }
  }
  func file(_ token: String) -> URL { cache.appendingPathComponent(token + ".ffi") }
  func clearSnapshot(_ token: String?) {
    guard !ephemeral, let token, UUID(uuidString: token) != nil else { return }
    let url = file(token)
    buildQueue.async {
      for f in [url, url.deletingPathExtension().appendingPathExtension("patch")] {
        try? FileManager.default.removeItem(at: f)
      }
    }
  }
  nonisolated static func contains(_ root: String, _ path: String) -> Bool {
    path == root || path.hasPrefix(root == "/" ? "/" : root + "/")
  }
  static func mounts() -> [URL] {
    (FileManager.default.mountedVolumeURLs(
      includingResourceValuesForKeys: [.volumeUUIDStringKey], options: [.skipHiddenVolumes]) ?? [])
      .filter { $0.path.hasPrefix("/Volumes/") }
  }
  static func uuid(_ url: URL) -> String? {
    (try? url.resourceValues(forKeys: [.volumeUUIDStringKey]))?.volumeUUIDString
  }
  func choose() {
    let panel = NSOpenPanel()
    panel.canChooseFiles = false
    panel.canChooseDirectories = true
    panel.allowsMultipleSelection = true
    panel.prompt = "加入索引"
    panel.message = "选择文件夹或外接盘。索引只保存在这台 Mac 上。"
    if panel.runModal() == .OK { for url in panel.urls { add(url) } }
  }
  func add(_ url: URL) {
    guard !ephemeral else { return }
    message = ""
    // Use the same physical path as FSEvents and Rust canonicalize().
    // Foundation's standardizedFileURL may turn /private/var into /var.
    guard let physical = realpath(url.path, nil) else {
      message = "无法访问此目录，请检查路径和权限"
      return
    }
    defer { free(physical) }
    let path = String(cString: physical)
    let mp = Self.mounts().first { Self.contains($0.path, path) }
    if path.hasPrefix("/Volumes/") && mp == nil {
      message = "未能确认外接盘的身份"
      return
    }
    let uuid = mp.flatMap(Self.uuid)
    if mp != nil && (uuid == nil || Self.mounts().filter({ Self.uuid($0) == uuid }).count != 1) {
      message = "无法唯一识别这块盘，未加入索引"
      return
    }
    let rel = mp.map { String(path.dropFirst($0.path.count)) }
    if locations.contains(where: {
      $0.volume == uuid && (Self.contains($0.root, path) || Self.contains(path, $0.root))
    }) {
      message = "这个位置与已添加的范围重叠"
      return
    }
    guard !Self.contains(cache.path, path) && path != "/Volumes" else {
      message = "请单独选择要搜索的磁盘或目录"
      return
    }
    config.locations.append(Location(root: path, volume: uuid, relative: rel))
    save()
    reconcile()
  }
  func reconcile(force: Bool = false, notification: Bool = false) {
    guard !ephemeral else { return }
    let previousLocations = locations
    let previousOnline = online
    let mounts = Self.mounts()
    for i in config.locations.indices {
      var s = config.locations[i]
      let id = s.id
      var available = s.enabled
      if let rel = s.relative {
        let candidates = mounts.filter { Self.uuid($0) == s.volume && s.volume != nil }
        if candidates.count == 1 {
          let mountedRoot = candidates[0].path + rel
          if s.root != mountedRoot {
            s.root = mountedRoot
            config.locations[i] = s
          }
        } else {
          available = false
        }
      }
      available = available && FileManager.default.fileExists(atPath: s.root)
      if !available {
        if notification && !online.contains(id) && tasks[id] == nil
          && (s.keep || s.token == nil || !s.enabled)
        {
          continue
        }
        errors[id] = nil
        watchers[id] = nil
        online.remove(id)
        tasks[id] = nil
        busy.remove(id)
        discardChanges(id)
        full.remove(id)
        if !s.keep && s.enabled {
          clearSnapshot(s.token)
          config.locations[i].token = nil
          config.locations[i].count = 0
        }
        continue
      }
      if force || !online.contains(id) || s.snapshotRoot != s.root {
        online.insert(id)
        watchers[id] = Watch(s.root) { [weak self] paths, reset in self?.receive(id, paths, reset) }
        if watchers[id] == nil { errors[id] = "实时监听不可用，请手动刷新" }
        refresh(id)
      }
    }
    if notification && previousLocations == locations && previousOnline == online { return }
    save()
    if notification { enqueueRefresh() } else { search() }
  }
  func edit(_ s: Location, rebuild: Bool) {
    guard let i = locations.firstIndex(where: { $0.id == s.id }) else { return }
    config.locations[i] = s
    if !s.keep && !online.contains(s.id) {
      clearSnapshot(s.token)
      config.locations[i].token = nil
      config.locations[i].count = 0
    }
    save()
    reconcile()
    if rebuild && online.contains(s.id) { refresh(s.id) }
  }
  func remove(_ id: String) {
    guard let s = locations.first(where: { $0.id == id }) else { return }
    config.locations.removeAll { $0.id == id }
    tasks[id] = nil
    watchers[id] = nil
    busy.remove(id)
    online.remove(id)
    discardChanges(id)
    full.remove(id)
    errors[id] = nil
    if scope == id { scope = "all" }
    save()
    search()
    clearSnapshot(s.token)
  }
  private func discardChanges(_ id: String) {
    manual.remove(id)
    pending[id] = nil
    pendingTrees[id] = nil
    delayedScan.removeValue(forKey: id)?.cancel()
  }
  func receive(_ id: String, _ paths: [String], _ reset: Bool) {
    guard let s = locations.first(where: { $0.id == id }), online.contains(id) else { return }
    if reset && !FileManager.default.fileExists(atPath: s.root) {
      reconcile()
      return
    }
    if reset { full.insert(id) }
    if !full.contains(id) {
      let excluded = s.rules(cache)["prefixes"] as? [String] ?? []
      let names = Set(Location.list(s.names))
      for raw in paths {
        let dir = raw.hasSuffix("/")
        let path = dir ? String(raw.dropLast()) : raw
        if !Self.contains(s.root, path) || excluded.contains(where: { Self.contains($0, path) }) {
          continue
        }
        if (s.hidden || !names.isEmpty)
          && path.dropFirst(s.root.count).split(separator: "/").contains(where: {
            (s.hidden && $0.hasPrefix(".")) || names.contains(String($0))
          })
        {
          continue
        }
        if path == s.root || (pending[id]?.count ?? 0) + (pendingTrees[id]?.count ?? 0) >= 4096 {
          full.insert(id)
          break
        }
        if dir {
          pendingTrees[id, default: []].insert(path)
        } else {
          pending[id, default: []].insert(path)
        }
      }
    }
    if full.contains(id) || pending[id] != nil || pendingTrees[id] != nil { schedule(id) }
  }
  private func schedule(_ id: String) {
    guard scheduled.insert(id).inserted else { return }
    // A fixed batching window also bounds latency under continuous writes.
    let delay: Double = suspended ? 4 : (resting ? 2 : 0.72)
    DispatchQueue.main.asyncAfter(deadline: .now() + delay) { [weak self] in
      guard let self else { return }
      self.scheduled.remove(id)
      self.process(id)
    }
  }
  func refresh(_ id: String) {
    delayedScan.removeValue(forKey: id)?.cancel()
    full.insert(id)
    manual.insert(id)
    process(id)
  }
  private func process(_ id: String) {
    guard online.contains(id), let s = locations.first(where: { $0.id == id }), s.enabled,
      tasks[id] == nil
    else { return }
    let explicit = manual.remove(id) != nil
    let rebuild = full.contains(id) || s.token == nil
    // Bound repeated full rescans after dropped/oversized batches. Explicit refresh bypasses this.
    if rebuild && !explicit, let last = lastAutoScan[id], uptime - last < 60 {
      if delayedScan[id] == nil {
        let work = DispatchWorkItem { [weak self] in
          self?.delayedScan[id] = nil
          self?.process(id)
        }
        delayedScan[id] = work
        DispatchQueue.main.asyncAfter(
          deadline: .now() + max(0, 60 - (uptime - last)), execute: work)
      }
      return
    }
    full.remove(id)
    let paths = Array(pending.removeValue(forKey: id) ?? [])
    let trees = Array(pendingTrees.removeValue(forKey: id) ?? [])
    guard rebuild || !paths.isEmpty || !trees.isEmpty else { return }
    let key = UUID()
    let token = rebuild ? key.uuidString : s.token!
    let url = file(token)
    let args: [String: Any] = [
      "op": rebuild ? "build" : "update", "root": s.root, "file": url.path, "rules": s.rules(cache),
      "paths": paths, "trees": trees,
    ]
    tasks[id] = key
    if rebuild {
      if !explicit { lastAutoScan[id] = uptime }
      busy.insert(id)
    }
    if errors[id] != nil && watchers[id] != nil { errors[id] = nil }
    buildQueue.async {
      let r = autoreleasepool { Rust.request(args) }
      DispatchQueue.main.async { [weak self] in
        guard let self else { return }
        guard self.tasks[id] == key, let i = self.locations.firstIndex(where: { $0.id == id })
        else {
          if rebuild { self.clearSnapshot(token) }
          return
        }
        if rebuild { self.busy.remove(id) }
        self.tasks[id] = nil
        if let e = r.error {
          self.errors[id] = e
        } else if r.rebuild == true {
          self.full.insert(id)
        } else if r.changed != false {
          if rebuild {
            var updated = self.config.locations[i]
            updated.token = token
            updated.snapshotRoot = s.root
            updated.count = r.count ?? 0
            updated.skipped = r.skipped ?? 0
            updated.updated = Date()
            self.config.locations[i] = updated
            self.save()
          }
          if self.scope == "all" || self.scope == id {
            if rebuild && s.token == nil {
              self.search(page: self.offset)
            } else {
              self.enqueueRefresh()
            }
          }
          if rebuild { self.clearSnapshot(s.token) }
        }
        if self.full.contains(id) || self.pending[id] != nil || self.pendingTrees[id] != nil {
          self.schedule(id)
        }
      }
    }
  }
  // Background work never blanks the displayed page, resets the idle deadline,
  // takes over a pending user request or replaces the last interactive timing.
  private func enqueueRefresh() {
    guard !suspended else { return }
    refreshNeeded = true
    guard !updateQueued else { return }
    updateQueued = true
    let wait = max(0.10, (resting ? 5.0 : 1.5) - (uptime - lastRefresh))
    DispatchQueue.main.asyncAfter(deadline: .now() + wait) { [weak self] in
      guard let self else { return }
      self.updateQueued = false
      guard self.refreshNeeded && !self.suspended else { return }
      if self.loading || self.total == nil {
        self.enqueueRefresh()
        return
      }
      self.search(page: self.offset, background: true)
    }
  }
  func search(page: Int = 0, background: Bool = false) {
    guard !suspended else { return }
    refreshNeeded = false
    let ticket = generation
    let serial = generation.next()
    if background {
      lastRefresh = uptime
      #if VERIFY
        quietQueries += 1
      #endif
    } else {
      idle?.cancel()
      resting = false
      let release = DispatchWorkItem { [weak self] in
        guard let self else { return }
        self.resting = true
        self.readQueue.async { ff_idle() }
      }
      idle = release
      DispatchQueue.main.asyncAfter(deadline: .now() + 15, execute: release)
    }
    let sources: [[String: Any]] = locations.compactMap { s in
      guard s.enabled, let token = s.token, scope == "all" || scope == s.id else { return nil }
      let offline = !online.contains(s.id) || (s.snapshotRoot != nil && s.snapshotRoot != s.root)
      if offline && (!s.keep || !config.offline) { return nil }
      return ["id": s.id, "offline": offline, "label": s.name, "file": file(token).path]
    }
    if sources.isEmpty {
      hits = []
      total = 0
      indexed = 0
      offset = 0
      elapsed = 0
      loading = false
      searchError = ""
      readQueue.async { ff_idle() }
      return
    }
    let requested = max(0, page)
    let onePass = background || unfiltered || sortKey != "name" || descending
    let releaseAfter = resting
    let args: [String: Any] = [
      "op": "search", "sources": sources, "query": query,
      "filter": presets.first { $0.id == filter }?.expression ?? "",
      "sort": ["column": sortKey, "descending": descending],
      "limit": pageSize, "offset": requested, "exact": onePass,
    ]
    if !background {
      loading = true
      total = nil
      searchError = ""
    }
    readQueue.async { [weak self] in
      guard ticket.matches(serial) else { return }
      defer { if releaseAfter { ff_idle() } }
      let r = autoreleasepool { Rust.request(args) }
      DispatchQueue.main.async { [weak self] in
        guard let self, ticket.matches(serial) else { return }
        if !background {
          self.loading = false
          self.elapsed = r.ms ?? 0
          self.presentation &+= 1
        }
        if self.searchError != (r.error ?? "") { self.searchError = r.error ?? "" }
        if background && r.error != nil { return }
        if r.error == nil && requested > 0 && r.hits?.isEmpty == true {
          self.search(page: 0, background: background)
          return
        }
        if self.hits != (r.hits ?? []) { self.hits = r.hits ?? [] }
        if self.indexed != (r.indexed ?? 0) { self.indexed = r.indexed ?? 0 }
        if self.offset != requested { self.offset = requested }
        if r.error != nil {
          self.total = 0
        } else if onePass && self.total != r.total {
          self.total = r.total
        }
      }
      guard !onePass, r.error == nil, ticket.matches(serial) else { return }
      var exact = args
      exact["exact"] = true
      exact["limit"] = 0
      exact["offset"] = 0
      let count = autoreleasepool { Rust.request(exact) }
      DispatchQueue.main.async { [weak self] in
        guard let self, ticket.matches(serial) else { return }
        if let e = count.error { self.searchError = e }
        self.total = count.total ?? 0
        if requested > 0 && requested >= (self.total ?? 0) { self.search() }
      }
    }
  }
  func openItem(_ item: SearchHitItem) {
    guard !item.isOffline && !loading else { return }
    if !NSWorkspace.shared.open(URL(fileURLWithPath: item.fullPath)) { message = "文件不可用，请刷新所在位置" }
  }
  func revealInFinder(_ item: SearchHitItem) {
    guard !item.isOffline && !loading else { return }
    NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: item.fullPath)])
  }
  func copyPath(_ item: SearchHitItem) { copy(item.fullPath) }
  func copyName(_ item: SearchHitItem) { copy(item.name) }
  private func copy(_ s: String) {
    NSPasteboard.general.clearContents()
    NSPasteboard.general.setString(s, forType: .string)
  }
}
