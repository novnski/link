import AppKit
import SwiftUI

final class ApplicationDelegate: NSObject, NSApplicationDelegate {
  func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
  func applicationDidFinishLaunching(_ notification: Notification) {
    if CommandLine.arguments.contains("--background") {
      NSApp.windows.first(where: { $0.canBecomeMain })?.orderBack(nil)
    }
  }
}

@main struct LinkDesktop: App {
  @NSApplicationDelegateAdaptor(ApplicationDelegate.self) var delegate
  @StateObject private var workspace = Workspace()
  var body: some Scene {
    Window("Link", id: "main") {
      WorkspaceView(m: workspace)
        .frame(minWidth: 690, minHeight: 448)
        .preferredColorScheme(
          workspace.theme == "System" ? nil : workspace.theme == "Light" ? .light : .dark)
    }
    .defaultSize(width: 1050, height: 704)
    .commands {
      SidebarCommands()
      CommandMenu("Link Workspace") {
        ForEach(Array(Page.allCases.prefix(7)), id: \.self) { page in
          Button(page.rawValue) { workspace.go(page) }
        }
        Divider()
        Button("Find anything") { workspace.focusSearch = true }.keyboardShortcut("k")
        Button("Reload") { workspace.refresh() }.keyboardShortcut("r")
        Button("Refresh tools") { _ = workspace.key("cmd-shift-r") }.keyboardShortcut(
          "r", modifiers: [.command, .shift]
        ).disabled(workspace.paired)
        Button("Edit access") { _ = workspace.key("cmd-p") }.keyboardShortcut("p").disabled(
          workspace.paired)
        Button("Copy selected path") { _ = workspace.key("cmd-c") }
        Divider()
        Button("Developer Tools") { workspace.go(.developer) }
        Button(workspace.paired ? "Open browser console" : "Link Workspace") {
          _ = workspace.key("cmd-j")
        }.keyboardShortcut("j")
      }
    }
  }
}

struct WorkspaceView: View {
  @ObservedObject var m: Workspace
  @FocusState private var focusing: Bool
  var selection: Binding<Page?> { Binding(get: { m.page }, set: { if let p = $0 { m.go(p) } }) }
  var body: some View {
    NavigationSplitView {
      List(selection: selection) {
        Section("Workspace") {
          ForEach(Array(Page.allCases.prefix(4)), id: \.self) { p in
            Label(p.rawValue, systemImage: p.icon).tag(p)
          }
        }
        Section("Manage") {
          Label("Approvals", systemImage: Page.approvals.icon).badge(m.pending.count).tag(
            Page.approvals)
          Label("Activity", systemImage: Page.activity.icon).tag(Page.activity)
          Label("Settings", systemImage: Page.settings.icon).tag(Page.settings)
        }
      }.listStyle(.sidebar)
        .safeAreaInset(edge: .top, spacing: 6) { workspaceMenu }
        .safeAreaInset(edge: .bottom) { sidebarFooter }
        .navigationSplitViewColumnWidth(min: 182, ideal: 212, max: 256)
    } detail: {
      detail
        .navigationTitle(m.searching ? "Search" : m.page.rawValue)
        .toolbar {
          ToolbarItem(placement: .navigation) {
            if m.route != .page(.home) || m.searching {
              Button {
                m.back()
              } label: {
                Image(systemName: "chevron.left")
              }.help("Back").accessibilityLabel("Back")
            }
          }
          ToolbarItem(placement: .primaryAction) {
            Menu {
              Button("Reload") { m.refresh() }
              Button("Developer Tools") { m.go(.developer) }
              if m.paired { Button("Open browser console") { m.openConsole() } }
              Divider()
              if !m.endpoint.isEmpty { Button("Copy gateway URL") { m.copy(m.endpoint) } }
              Picker("Appearance", selection: $m.theme) {
                ForEach(["System", "Light", "Dark"], id: \.self) { Text($0) }
              }
            } label: {
              Label("Options", systemImage: "ellipsis.circle")
            }.help("Workspace options")
          }
        }
        .searchable(text: $m.query, placement: .toolbar, prompt: "Find anything")
        .linkFocus($focusing)
    }
    .tint(Color(red: 0.08, green: 0.61, blue: 0.79))
    .onChange(of: m.focusSearch) { value in
      focusing = value
      if value, let window = NSApp.keyWindow {
        if #unavailable(macOS 15.0) {
          window.toolbar?.items.compactMap { ($0 as? NSSearchToolbarItem)?.searchField }.first?
            .selectText(nil)
        }
      }
    }
    .onChange(of: focusing) { m.focusSearch = $0 }
    .sheet(item: $m.edit) { _ in PolicyView(m: m) }
    .sheet(item: $m.inspector) { item in InspectorView(m: m, tool: item) }
    .confirmationDialog(
      m.decision?.title ?? "Confirm",
      isPresented: Binding(get: { m.decision != nil }, set: { if !$0 { m.decision = nil } }),
      titleVisibility: .visible, presenting: m.decision
    ) { value in
      Button(value.button, role: value.destructive ? .destructive : nil) { value.apply() }
      Button("Cancel", role: .cancel) {}
    } message: {
      Text($0.body)
    }
    .task {
      #if LINK_JOURNEY
        Journey.start(m)
      #endif
      await m.start()
    }
  }
  private var workspaceMenu: some View {
    HStack(spacing: 8) {
      Image(nsImage: NSApplication.shared.applicationIconImage).resizable().frame(
        width: 38, height: 38)
      VStack(alignment: .leading, spacing: 2) {
        Text(m.display).font(.headline).lineLimit(1)
        Text(m.paired ? "Team workspace" : "This computer").font(.callout).foregroundStyle(
          .secondary)
      }
      Spacer()
      Image(systemName: "chevron.up.chevron.down").foregroundStyle(.secondary).font(.caption)
    }
    .padding(.horizontal, 14).padding(.vertical, 9)
    .overlay {
      Menu {
        Button("Personal · This computer") { m.switchTo("local") }
        ForEach(m.choices) { c in
          Button(c.title + " · " + c.text("profile")) { m.switchTo(c.title) }
        }
      } label: {
        Color.clear.frame(maxWidth: .infinity, minHeight: 30).contentShape(Rectangle())
      }
      .menuStyle(.borderlessButton).menuIndicator(.hidden).accessibilityLabel("Switch workspace")
      .disabled(m.busy)
    }.help(m.profileLine)
  }
  private var sidebarFooter: some View {
    VStack(alignment: .leading, spacing: 15) {
      Button {
        m.go(.developer)
      } label: {
        Label("Developer Tools", systemImage: "terminal")
      }.buttonStyle(.plain).foregroundStyle(
        m.page == .developer ? Color.accentColor : Color.secondary
      )
      .controlID("developer-tools")
      if !m.endpoint.isEmpty {
        Button {
          m.copy(m.endpoint)
        } label: {
          Text(m.endpoint).lineLimit(1).truncationMode(.middle).font(.caption).foregroundStyle(
            .secondary)
        }.buttonStyle(.plain).help("Copy " + m.endpoint).accessibilityLabel("Copy gateway URL")
      }
      Divider()
      HStack(spacing: 10) {
        Image(systemName: "person.crop.circle.fill").font(.system(size: 29)).foregroundStyle(
          .secondary)
        VStack(alignment: .leading, spacing: 1) {
          Text(m.user).fontWeight(.medium).lineLimit(1)
          Text(m.paired ? m.profileLine : m.accountRole).font(.caption).foregroundStyle(.secondary)
            .lineLimit(1)
        }
        Spacer()
        Text(m.loading ? "Loading" : m.online ? "Online" : "Offline").font(
          .caption2.weight(.medium)
        ).foregroundStyle(m.online ? Color.secondary : Color.orange).padding(.horizontal, 6)
          .padding(.vertical, 3).background(.quaternary, in: Capsule())
      }.help(m.accountRole + " · " + m.profileLine)
    }.padding(.horizontal, 17).padding(.bottom, 16)
  }
  private var detail: some View {
    ScrollViewReader { proxy in
      ScrollView {
        VStack(alignment: .leading, spacing: 24) {
          if m.busy { ProgressView().controlSize(.small) }
          if !m.error.isEmpty {
            Label(m.error, systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
              .textSelection(.enabled)
          }
          if !m.status.isEmpty { Text(m.status).foregroundStyle(.secondary) }
          if m.loading {
            ProgressView("Opening workspace…")
          } else if !m.online {
            Heading(
              "Gateway unavailable",
              "Check the selected workspace. Link will reconnect without resubmitting actions.")
            Button("Retry") { m.refresh() }.buttonStyle(.borderedProminent).controlSize(.large)
          } else if m.searching {
            SearchResults(m: m)
          } else {
            destination
          }
        }.frame(maxWidth: 760, alignment: .leading).padding(.horizontal, 36).padding(.top, 24)
          .padding(.bottom, 32).frame(maxWidth: .infinity)
      }.id(m.routeID)
        .onChange(of: m.selection) { id in if !id.isEmpty { proxy.scrollTo(id) } }
    }
  }
  @ViewBuilder var destination: some View {
    switch m.route {
    case .page(.home): HomeView(m: m)
    case .page(.connections): ConnectionsView(m: m)
    case .page(.skills): SkillsView(m: m)
    case .page(.agents): AgentsView(m: m)
    case .page(.approvals): ApprovalsView(m: m)
    case .page(.activity): ActivityView(m: m)
    case .page(.settings): SettingsView(m: m)
    case .page(.developer): DeveloperView(m: m)
    case .service(let id): ServiceView(m: m, id: id)
    case .review(let id): ReviewView(m: m, id: id)
    case .skill(let id): SkillView(m: m, id: id)
    case .agent(let id): AgentView(m: m, id: id)
    case .event(let id): EventView(m: m, id: id)
    case .setup(let step): SetupView(m: m, step: step)
    }
  }
}

extension View {
  @ViewBuilder fileprivate func linkFocus(_ focus: FocusState<Bool>.Binding) -> some View {
    if #available(macOS 15.0, *) { self.searchFocused(focus) } else { self }
  }
}
