import SwiftUI

struct SettingsView: View {
  @ObservedObject var vm: EngineViewModel
  @Environment(\.dismiss) private var dismiss
  @State private var name = ""
  @State private var rule = ""
  @State private var editing: Location?
  @State private var removing: Location?
  var body: some View {
    VStack(alignment: .leading, spacing: 14) {
      TabView {
        VStack(alignment: .leading, spacing: 12) {
          HStack {
            Text("搜索位置").font(.headline)
            Spacer()
            Button("添加文件夹或磁盘…") { vm.choose() }
          }
          if !vm.message.isEmpty { Text(vm.message).foregroundStyle(.orange) }
          List(vm.locations) { s in
            HStack(spacing: 12) {
              Image(systemName: s.external ? "externaldrive" : "folder").font(.title2)
                .foregroundStyle(Color.accentColor)
              VStack(alignment: .leading, spacing: 4) {
                Text(s.root).lineLimit(1).truncationMode(.middle).help(s.root)
                Text(status(s)).font(.caption).foregroundStyle(.secondary)
                if let e = vm.errors[s.id] { Text(e).font(.caption).foregroundStyle(.orange) }
              }
              Spacer()
              Button("刷新") { vm.refresh(s.id) }.disabled(
                !vm.online.contains(s.id) || vm.busy.contains(s.id))
              Button("选项") { editing = s }
              Toggle(
                "",
                isOn: Binding(
                  get: { s.enabled },
                  set: { v in
                    var d = s
                    d.enabled = v
                    if !v && vm.scope == s.id { vm.scope = "all" }
                    vm.edit(d, rebuild: false)
                  })
              ).labelsHidden().toggleStyle(.switch)
              Button {
                removing = s
              } label: {
                Image(systemName: "trash")
              }.buttonStyle(.borderless).help("移除索引")
            }.padding(.vertical, 6)
          }
          .overlay { if vm.locations.isEmpty { Text("尚未添加位置").foregroundStyle(.secondary) } }
          Text("在「选项」中设置离线保留与排除目录。外接盘重连后会自动校验。").font(.callout).foregroundStyle(.secondary)
        }.padding().tabItem { Label("位置与磁盘", systemImage: "externaldrive") }
        VStack(alignment: .leading, spacing: 12) {
          Text("自定义过滤器").font(.headline)
          List(vm.config.presets) { p in
            HStack {
              Text(p.name).frame(width: 110, alignment: .leading)
              Text(p.expression).font(.system(.callout, design: .monospaced)).lineLimit(2)
              Spacer()
              Button("编辑") {
                name = p.name
                rule = p.expression
              }
              Button {
                vm.config.presets.removeAll { $0.id == p.id }
                if vm.filter == p.id { vm.filter = "all" }
                vm.save()
              } label: {
                Image(systemName: "trash")
              }.buttonStyle(.borderless)
            }
          }.overlay {
            if vm.config.presets.isEmpty {
              Text("可保存常用查询，与搜索框中的关键词组合使用").foregroundStyle(.secondary)
            }
          }
          HStack {
            TextField("名称", text: $name).frame(width: 120)
            TextField("例如 ext:java;rs !path:/target/", text: $rule)
            Button("保存并使用") { save() }.disabled(
              name.trimmingCharacters(in: .whitespaces).isEmpty || rule.isEmpty)
          }
          Text("可用条件：ext:pdf;docx   size:>1gb   dm:last7days   vol:素材盘   offline:").font(.callout)
            .foregroundStyle(.secondary)
        }.padding().tabItem { Label("过滤器", systemImage: "line.3.horizontal.decrease.circle") }
        UpdateSettings().tabItem { Label("关于与更新", systemImage: "arrow.down.circle") }
      }
      HStack {
        Text("⌥ 空格 显示或隐藏　　⌘ ↩ 在 Finder 中显示　　空格 快速查看").foregroundStyle(.secondary).font(.callout)
        Spacer()
        Button("完成") { dismiss() }.keyboardShortcut(.defaultAction)
      }
    }.padding(18).frame(width: 710, height: 475)
      .sheet(item: $editing) { s in LocationEditor(vm: vm, draft: s) }
      .alert(
        "移除这份索引？",
        isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }),
        presenting: removing
      ) { s in
        Button("取消", role: .cancel) {}
        Button("移除", role: .destructive) { vm.remove(s.id) }
      } message: { s in
        Text("仅移除 \(s.name) 的本机索引，保留原文件。")
      }
  }
  func status(_ s: Location) -> String {
    let state =
      !s.enabled ? "已停用" : vm.busy.contains(s.id) ? "更新中" : vm.online.contains(s.id) ? "在线" : "离线"
    var parts = [state, s.keep ? "保留离线索引" : "仅在线"]
    if let date = s.updated {
      parts.append("上次完整扫描 " + date.formatted(date: .numeric, time: .shortened))
    }
    if s.skipped > 0 { parts.append("跳过 \(s.skipped) 项") }
    return parts.joined(separator: " · ")
  }
  func save() {
    let n = name.trimmingCharacters(in: .whitespaces)
    let i = vm.config.presets.firstIndex { $0.name == n }
    let preset = Preset(
      id: i.map { vm.config.presets[$0].id } ?? UUID().uuidString, name: n, expression: rule)
    if let i { vm.config.presets[i] = preset } else { vm.config.presets.append(preset) }
    vm.save()
    vm.filter = preset.id
    name = ""
    rule = ""
  }
}
struct LocationEditor: View {
  @ObservedObject var vm: EngineViewModel
  @State var draft: Location
  @Environment(\.dismiss) var dismiss
  var body: some View {
    VStack(alignment: .leading, spacing: 14) {
      Text(draft.root).font(.headline).lineLimit(2)
      Toggle("断开后仍能搜索文件名和路径", isOn: $draft.keep)
      Toggle("跳过以点开头的隐藏项目", isOn: $draft.hidden)
      Text("排除名称，使用英文逗号分隔")
      TextField(".git, node_modules, target", text: $draft.names)
      Text("排除路径，支持相对此位置的子目录")
      TextField("build, cache/tmp", text: $draft.prefixes)
      HStack {
        Spacer()
        Button("取消") { dismiss() }
        Button("保存") {
          guard var s = vm.locations.first(where: { $0.id == draft.id }) else {
            dismiss()
            return
          }
          let rebuild =
            s.names != draft.names || s.hidden != draft.hidden || s.prefixes != draft.prefixes
          s.keep = draft.keep
          s.hidden = draft.hidden
          s.names = draft.names
          s.prefixes = draft.prefixes
          vm.edit(s, rebuild: rebuild)
          dismiss()
        }.keyboardShortcut(.defaultAction)
      }
    }.padding(20).frame(width: 460)
  }
}
