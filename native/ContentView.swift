import SwiftUI

struct ContentView: View {
  @ObservedObject var vm: EngineViewModel
  @FocusState private var focused: Bool
  var body: some View {
    VStack(spacing: 0) {
      HStack(spacing: 10) {
        HStack(spacing: 7) {
          Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
          TextField("搜索文件名或条件，如  合同 ext:pdf", text: $vm.query)
            .font(.system(size: 15)).textFieldStyle(.plain).focused($focused)
            .onSubmit { if let hit = vm.hits.first { vm.openItem(hit) } }
            .onExitCommand { if !vm.query.isEmpty { vm.query = "" } else { NSApp.hide(nil) } }
            .onMoveCommand { direction in
              if direction == .down {
                NotificationCenter.default.post(name: .focusResults, object: nil)
              }
            }
          if !vm.query.isEmpty {
            Button {
              vm.query = ""
              focused = true
            } label: {
              Image(systemName: "xmark.circle.fill")
            }.buttonStyle(.plain).foregroundStyle(.secondary)
          }
        }
        .padding(.horizontal, 10).frame(height: 32)
        .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 7))
        .overlay(
          RoundedRectangle(cornerRadius: 7).stroke(
            focused ? Color.accentColor.opacity(0.75) : Color.secondary.opacity(0.25),
            lineWidth: focused ? 1.5 : 1))
        Picker("过滤器", selection: $vm.filter) { ForEach(vm.presets) { p in Text(p.name).tag(p.id) } }
          .labelsHidden().frame(width: 116)
        Picker("位置", selection: $vm.scope) {
          Text("所有位置").tag("all")
          ForEach(vm.locations.filter { $0.enabled }) { s in Text(s.name).tag(s.id) }
        }.labelsHidden().frame(width: 126)
        Button {
          vm.settings = true
        } label: {
          Image(systemName: "slider.horizontal.3")
        }.help("管理搜索位置与过滤器").keyboardShortcut(",", modifiers: .command)
      }.padding(.horizontal, 14).padding(.vertical, 10)
      Divider()
      if !vm.message.isEmpty || !vm.errors.isEmpty {
        HStack {
          Image(systemName: "exclamationmark.triangle").foregroundStyle(.orange)
          Text(vm.message.isEmpty ? vm.errors.values.sorted().first ?? "" : vm.message).lineLimit(1)
          Spacer()
          Button("查看设置") { vm.settings = true }.buttonStyle(.link)
          if !vm.message.isEmpty {
            Button {
              vm.message = ""
            } label: {
              Image(systemName: "xmark")
            }.buttonStyle(.plain)
          }
        }.font(.callout).padding(8)
        Divider()
      }
      if vm.locations.isEmpty {
        VStack(spacing: 16) {
          Spacer()
          Image(systemName: "folder.badge.plus").font(.system(size: 48, weight: .light))
            .foregroundStyle(Color.accentColor)
          Text("先选择要搜索的位置").font(.title2.weight(.semibold))
          Text("可以添加文件夹、外接 SSD 或 U 盘。索引只保存在本机。").foregroundStyle(.secondary)
          Button("添加搜索位置…") { vm.choose() }.keyboardShortcut("o").controlSize(.large).buttonStyle(
            .borderedProminent)
          Spacer()
        }.frame(maxWidth: .infinity).background(Color(nsColor: .textBackgroundColor))
      } else {
        ResultTableView(
          hits: vm.hits, presentation: vm.presentation, sortKey: vm.sortKey,
          descending: vm.descending, onSort: vm.sortBy, onOpen: vm.openItem,
          onReveal: vm.revealInFinder, onCopyPath: vm.copyPath,
          onCopyName: vm.copyName
        )
        .overlay {
          if vm.hits.isEmpty && !vm.loading {
            VStack(spacing: 10) {
              Image(systemName: vm.busy.isEmpty ? "magnifyingglass" : "arrow.triangle.2.circlepath")
                .font(.title)
              Text(
                !vm.searchError.isEmpty
                  ? vm.searchError
                  : (!vm.busy.isEmpty ? "正在更新索引…" : vm.indexed == 0 ? "当前范围没有可搜索的文件" : "没有匹配的文件"))
              if vm.indexed == 0 && vm.busy.isEmpty { Button("管理搜索位置") { vm.settings = true } }
            }.foregroundStyle(.secondary)
          }
        }
      }
      Divider()
      HStack(spacing: 12) {
        Group {
          if vm.indexed == 0 && !vm.busy.isEmpty {
            Text("正在建立索引…")
          } else {
            Text(vm.total.map { "\($0.formatted()) 个结果" } ?? "统计中…")
          }
        }.frame(minWidth: 118, alignment: .leading)
        if vm.showTiming {
          Text(String(format: "%.2f ms", vm.elapsed)).frame(width: 78, alignment: .leading)
            .help("最近一次主动搜索的首页或翻页耗时")
        }
        if vm.showIndexSize { Text("已索引 \(vm.indexed.formatted()) 项") }
        Spacer()
        Toggle(
          "显示离线",
          isOn: Binding(
            get: { vm.config.offline },
            set: {
              vm.config.offline = $0
              vm.save()
              vm.search()
            })
        ).toggleStyle(.checkbox)
        if !vm.hits.isEmpty { Text("\(vm.offset+1)–\(vm.offset+vm.hits.count)") }
        HStack(spacing: 4) {
          Button {
            vm.search(page: vm.offset - vm.pageSize)
          } label: {
            Image(systemName: "chevron.left")
          }
          .disabled(vm.offset == 0 || vm.loading).keyboardShortcut("[", modifiers: .command).help(
            "上一页")
          Button {
            vm.search(page: vm.offset + vm.pageSize)
          } label: {
            Image(systemName: "chevron.right")
          }
          .disabled((vm.total ?? 0) <= vm.offset + vm.pageSize || vm.loading).keyboardShortcut(
            "]", modifiers: .command
          ).help("下一页")
        }
      }.font(.system(size: 12)).monospacedDigit().foregroundStyle(.secondary).padding(
        .horizontal, 14
      ).frame(height: 34)
    }.frame(minWidth: 820, minHeight: 420)
      .background(Color(nsColor: .windowBackgroundColor))
      .sheet(isPresented: $vm.settings) { SettingsView(vm: vm) }
      .onAppear { focused = true }
      .onReceive(NotificationCenter.default.publisher(for: .focusSearchField)) { _ in focused = true
      }
  }
}
extension Notification.Name {
  static let focusSearchField = Notification.Name("flashfind.focus")
  static let focusResults = Notification.Name("flashfind.results")
}
