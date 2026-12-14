import AppKit
import SwiftUI

struct GitHubRelease: Decodable {
  let tag_name: String
  let draft: Bool
  let prerelease: Bool
  struct Asset: Decodable { let name: String }
  let assets: [Asset]
  static func version(_ tag: String) -> [Int]? {
    let s = tag.hasPrefix("v") ? tag.dropFirst() : tag[...]
    let v = s.split(separator: ".", omittingEmptySubsequences: false)
    guard
      v.count == 3
        && v.allSatisfy({
          !$0.isEmpty && $0.utf8.allSatisfy { (48...57).contains($0) } && Int($0) != nil
        })
    else { return nil }
    return v.compactMap { Int($0) }
  }
  func newer(than current: String) throws -> Bool {
    guard !draft && !prerelease, let remote = Self.version(tag_name),
      let local = Self.version(current)
    else { throw URLError(.cannotParseResponse) }
    return local.lexicographicallyPrecedes(remote)
  }
  static let base = "https://github.com/wanglilli/FlashFind/releases"
  var notes: URL { URL(string: Self.base + "/tag/" + tag_name)! }
  var installer: URL? {
    guard let v = Self.version(tag_name) else { return nil }
    let file = "FlashFind-" + v.map(String.init).joined(separator: ".") + "-arm64.dmg"
    guard assets.contains(where: { $0.name == file }) else { return nil }
    return URL(string: Self.base + "/download/" + tag_name + "/" + file)
  }
}

@MainActor final class UpdateChecker: ObservableObject {
  static let shared = UpdateChecker()
  static let current =
    Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "0.4.0"
  @Published var status = ""
  @Published var checking = false
  @Published var newer: GitHubRelease?
  private var timer: Timer?
  private let key = "checkForUpdatesAutomatically"
  func configure() {
    timer?.invalidate()
    timer = nil
    guard UserDefaults.standard.bool(forKey: key) else { return }
    check(manual: false)
    timer = Timer.scheduledTimer(withTimeInterval: 3600, repeats: true) { _ in
      Task { @MainActor in UpdateChecker.shared.check(manual: false) }
    }
    timer?.tolerance = 300
  }
  func check(manual: Bool) {
    guard !checking else { return }
    let defaults = UserDefaults.standard
    if !manual {
      guard defaults.bool(forKey: key) else { return }
      if let last = defaults.object(forKey: "lastUpdateCheck") as? Date,
        Date().timeIntervalSince(last) < 86400
      {
        return
      }
    }
    checking = true
    status = "正在检查更新…"
    Task {
      defer { checking = false }
      do {
        let rel = try await Self.latest()
        let available = try rel.newer(than: Self.current)
        defaults.set(Date(), forKey: "lastUpdateCheck")
        newer = available ? rel : nil
        status = available ? "发现新版本 \(rel.tag_name)" : "当前已是最新稳定版"
        if manual
          || (available && defaults.bool(forKey: key)
            && defaults.string(forKey: "lastNotifiedRelease") != rel.tag_name)
        {
          if available { defaults.set(rel.tag_name, forKey: "lastNotifiedRelease") }
          showResult()
        }
      } catch {
        status = "未能查询 GitHub Releases，请检查网络或稍后重试。"
        if manual { showResult(failed: true) }
      }
    }
  }
  static func latest() async throws -> GitHubRelease {
    var req = URLRequest(
      url: URL(string: "https://api.github.com/repos/wanglilli/FlashFind/releases/latest")!,
      cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 15)
    req.setValue("application/vnd.github+json", forHTTPHeaderField: "Accept")
    req.setValue("FlashFind/" + Self.current, forHTTPHeaderField: "User-Agent")
    let session = URLSession(configuration: .ephemeral)
    defer { session.finishTasksAndInvalidate() }
    do {
      let (data, resp) = try await session.data(for: req)
      guard let http = resp as? HTTPURLResponse, http.statusCode == 200,
        http.url?.host == "api.github.com"
      else { throw URLError(.badServerResponse) }
      return try JSONDecoder().decode(GitHubRelease.self, from: data)
    } catch {
      // Public GitHub networks may share the anonymous API rate limit.
      // A redirect from the canonical latest page supplies the stable tag.
      let url = URL(string: GitHubRelease.base + "/latest")!
      var fallback = URLRequest(
        url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 15)
      fallback.setValue("FlashFind/" + Self.current, forHTTPHeaderField: "User-Agent")
      let (_, response) = try await session.data(for: fallback)
      guard let http = response as? HTTPURLResponse, http.statusCode == 200, let target = http.url,
        target.scheme == "https", target.host == "github.com",
        target.deletingLastPathComponent().path == url.deletingLastPathComponent().path + "/tag",
        GitHubRelease.version(target.lastPathComponent) != nil
      else { throw URLError(.badServerResponse) }
      return GitHubRelease(
        tag_name: target.lastPathComponent, draft: false, prerelease: false, assets: [])
    }
  }
  private func showResult(failed: Bool = false) {
    let alert = NSAlert()
    alert.messageText = status
    if let rel = newer, !failed {
      alert.informativeText = "当前版本 \(Self.current)。下载后请退出 FlashFind，打开磁盘映像并将新版拖入应用程序文件夹。"
      alert.addButton(withTitle: rel.installer == nil ? "查看发布页" : "下载安装包")
      alert.addButton(withTitle: "稍后")
      if rel.installer != nil { alert.addButton(withTitle: "更新说明") }
      let response = alert.runModal()
      if response == .alertFirstButtonReturn {
        NSWorkspace.shared.open(rel.installer ?? rel.notes)
      } else if response == .alertThirdButtonReturn {
        NSWorkspace.shared.open(rel.notes)
      }
    } else {
      alert.informativeText = "FlashFind \(Self.current)"
      alert.addButton(withTitle: "好")
      alert.addButton(withTitle: "前往发布页")
      if alert.runModal() == .alertSecondButtonReturn {
        NSWorkspace.shared.open(URL(string: GitHubRelease.base)!)
      }
    }
  }
}

struct UpdateSettings: View {
  @ObservedObject var checker = UpdateChecker.shared
  @AppStorage("checkForUpdatesAutomatically") var automatic = false
  var body: some View {
    VStack(spacing: 14) {
      Image(nsImage: NSApplication.shared.applicationIconImage).resizable().frame(
        width: 96, height: 96)
      Text("FlashFind \(UpdateChecker.current)").font(.title2.bold())
      Text("本地文件搜索 · Apple Silicon").foregroundStyle(.secondary)
      Button(checker.checking ? "正在检查…" : "检查更新…") { checker.check(manual: true) }.disabled(
        checker.checking)
      if !checker.status.isEmpty { Text(checker.status).font(.callout) }
      Toggle("每天自动检查一次稳定版更新", isOn: $automatic)
        .onChange(of: automatic) { _, _ in checker.configure() }
      Text("检查更新时仅访问 GitHub Releases。文件名、路径和搜索记录保留在本机。")
        .font(.caption).foregroundStyle(.secondary)
      Link("查看所有版本", destination: URL(string: GitHubRelease.base)!)
    }.frame(maxWidth: .infinity, maxHeight: .infinity)
  }
}
