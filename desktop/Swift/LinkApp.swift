import AppKit
import Darwin
import SwiftUI

final class ApplicationDelegate: NSObject, NSApplicationDelegate {
  func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
  func applicationDidFinishLaunching(_ notification: Notification) {
    if CommandLine.arguments.contains("--background") {
      NSApp.windows.first(where: { $0.canBecomeMain })?.orderBack(nil)
    }
  }
}

/// Finder supplies the bundle's LSEnvironment. Direct launches skip that
/// step, and libmalloc reads its option before Swift enters main. Follow
/// the original desktop launcher and replace this process image only once.
@main enum LinkEntry {
  @MainActor static func main() {
    if getenv("MallocSpaceEfficient") == nil, getenv("LINK_MALLOC_BOOTSTRAPPED") == nil,
      let executable = Bundle.main.executablePath, executable.hasPrefix("/"),
      setenv("LINK_MALLOC_BOOTSTRAPPED", "1", 0) == 0
    {
      if setenv("MallocSpaceEfficient", "1", 0) == 0 {
        execv(executable, CommandLine.unsafeArgv)
        unsetenv("MallocSpaceEfficient")
      }
      unsetenv("LINK_MALLOC_BOOTSTRAPPED")
    }
    signal(SIGPIPE, SIG_IGN)
    #if LINK_JOURNEY
      Journey.prepareBackground()
    #endif
    LinkDesktop.main()
  }
}

struct LinkDesktop: App {
  @NSApplicationDelegateAdaptor(ApplicationDelegate.self) var delegate
  init() { MarkBook.installFont() }
  @StateObject private var workspace = Workspace()
  var body: some Scene {
    Window("Link", id: "main") {
      WorkspaceView(m: workspace)
        .frame(minWidth: 690, minHeight: 448)
        .preferredColorScheme(
          workspace.theme == "System" ? nil : workspace.theme == "Light" ? .light : .dark)
    }
    .defaultSize(width: 1046, height: 676)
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
        Button("Copy selected path or schema") { _ = workspace.key("cmd-shift-c") }
          .keyboardShortcut("c", modifiers: [.command, .shift])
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
  @State private var shortWindow = false
  private var backButton: some View {
    Button {
      m.back()
    } label: {
      Image(systemName: "chevron.left")
    }.help("Back").accessibilityLabel("Back")
  }
  private func destination(_ page: Page) -> some View {
    let active = m.page == page
    return Button {
      m.go(page)
    } label: {
      HStack(spacing: 8) {
        Image(systemName: page.icon).font(.system(size: 13, weight: .regular))
          .frame(width: 16).accessibilityHidden(true)
        Text(page.rawValue).font(.custom("Geist", size: 13).weight(active ? .medium : .regular))
        Spacer(minLength: 0)
        if page == .approvals && !m.pending.isEmpty {
          Text("\(m.pending.count)").font(.callout.monospacedDigit()).padding(.horizontal, 6)
            .background(.primary.opacity(0.08), in: RoundedRectangle(cornerRadius: 5))
        }
      }
      .foregroundStyle(.primary).padding(.horizontal, 11).frame(minHeight: 36)
      .background(.primary.opacity(active ? 0.08 : 0), in: RoundedRectangle(cornerRadius: 7))
      .contentShape(Rectangle())
    }.buttonStyle(.plain).accessibilityAddTraits(active ? .isSelected : [])
      .controlID("nav-" + page.rawValue.lowercased())
      .listRowInsets(EdgeInsets(top: 0, leading: -4, bottom: 0, trailing: -5))
  }
  var body: some View {
    NavigationSplitView {
      List {
        Section {
          destination(.connections)
          destination(.skills)
          destination(.agents)
        } header: {
          Text("Library").padding(.leading, 7).padding(.bottom, shortWindow ? 0 : 4)
        }
        Section {
          destination(.approvals)
          destination(.activity)
          destination(.settings)
        } header: {
          Text("Manage").padding(.leading, 7).padding(.top, shortWindow ? 0 : 7).padding(
            .bottom, shortWindow ? 0 : 6)
        }
      }.listStyle(.sidebar)
        .safeAreaInset(edge: .top, spacing: shortWindow ? 1 : 24) { workspaceMenu }
        .safeAreaInset(edge: .bottom) { sidebarFooter }
        .background(
          GeometryReader { g in
            Color.clear.onAppear { shortWindow = g.size.height < 540 }.onChange(
              of: g.size.height < 540
            ) { shortWindow = $0 }
          }
        )
        .navigationSplitViewColumnWidth(min: 168, ideal: 181, max: 181)
    } detail: {
      primaryContent
        .navigationTitle(m.searching ? "Search" : m.page.rawValue)
        .toolbar {
          let canBack = m.route != .page(m.page) || m.searching
          if #available(macOS 26, *) {
            // Keep the toolbar stable during search. AppKit draws the bezel
            // separately from the SwiftUI button, so hide both together.
            ToolbarItem(placement: .navigation) {
              backButton.disabled(!canBack).opacity(canBack ? 1 : 0)
                .allowsHitTesting(canBack).accessibilityHidden(!canBack)
            }.sharedBackgroundVisibility(canBack ? .automatic : .hidden)
          } else if canBack {
            ToolbarItem(placement: .navigation) { backButton }
          }
          ToolbarItem(placement: .primaryAction) {
            if m.page == .connections && !m.services.isEmpty {
              Button {
                m.beginSetup()
              } label: {
                Image(systemName: "plus")
              }.accessibilityLabel("Add connection").help("Add connection").controlID(
                "add-connection")
            }
          }
          ToolbarItem(placement: .primaryAction) {
            Menu {
              Button("Overview") { m.go(.home) }
              Button("Reload") { m.refresh() }
              Button("Developer Tools") { m.go(.developer) }
              if m.paired { Button("Open browser console") { m.openConsole() } }
              Divider()
              if !m.endpoint.isEmpty { Button("Copy gateway URL") { m.copy(m.endpoint) } }
              Picker("Appearance", selection: $m.theme) {
                ForEach(["System", "Light", "Dark"], id: \.self) { Text($0) }
              }
            } label: {
              Label("Help and options", systemImage: "questionmark.circle")
            }.help("Workspace options")
          }
        }
        .searchable(text: $m.query, placement: .toolbar, prompt: "Find anything")
        .linkFocus($focusing)
    }
    .tint(.accentColor)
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
        width: 27, height: 27)
      VStack(alignment: .leading, spacing: 2) {
        Text(m.paired ? m.display : "Link").font(.headline).lineLimit(1)
        Text(m.paired ? "Work profile" : "On this Mac").font(.callout).lineLimit(1).foregroundStyle(
          .secondary)
      }
      Spacer()
      Image(systemName: "chevron.up.chevron.down").foregroundStyle(.secondary).font(.caption)
    }
    .padding(.horizontal, 17).padding(.vertical, 10)
    .overlay {
      Menu {
        Button("Personal · This computer") { m.switchTo("local") }
        if !m.paired { Button("Add work access…") { m.open(.panel(.pair)) } }
        if m.canAdmin { Button("Team administration…") { m.openAdmin() } }
        ForEach(m.choices) { c in
          Button(c.title + " · " + c.text("profile")) { m.switchTo(c.title) }
        }
        if !m.paired && !m.library["shared"].flag && !m.choices.isEmpty {
          Section("Browse together") {
            ForEach(m.choices) { c in Button("Personal + " + c.title) { m.browse(c.title) } }
          }
        }
      } label: {
        Color.clear.frame(maxWidth: .infinity, minHeight: 30).contentShape(Rectangle())
      }
      .menuStyle(.borderlessButton).menuIndicator(.hidden).accessibilityLabel("Switch workspace")
      .disabled(m.busy)
    }.help(m.profileLine)
  }
  private var sidebarFooter: some View {
    VStack(alignment: .leading, spacing: shortWindow ? 7 : 17) {
      Button {
        m.go(.developer)
      } label: {
        Label("Developer Tools", systemImage: "terminal")
      }.buttonStyle(.plain).foregroundStyle(
        m.page == .developer ? Color.accentColor : Color.primary
      )
      .controlID("developer-tools")
      if m.technical && !m.endpoint.isEmpty {
        Button {
          m.copy(m.endpoint)
        } label: {
          Text(m.endpoint).lineLimit(1).truncationMode(.middle).font(.caption).foregroundStyle(
            .secondary)
        }.buttonStyle(.plain).help("Copy " + m.endpoint).accessibilityLabel("Copy gateway URL")
      }
      Divider()
      let initials = m.user.split(whereSeparator: { $0.isWhitespace }).prefix(2).compactMap(\.first)
      let status = m.loading ? "Loading" : m.online ? "Online" : "Offline"
      HStack(spacing: 10) {
        Text(String(initials).uppercased()).font(.custom("Geist", size: 12).weight(.medium))
          .foregroundStyle(.black.opacity(0.83)).lineLimit(1).minimumScaleFactor(0.72)
          .frame(width: 32, height: 32)
          .background(
            LinearGradient(
              colors: [
                Color(red: 1, green: 0.86, blue: 0.54),
                Color(red: 1, green: 0.59, blue: 0.47), Color(red: 0.86, green: 0.54, blue: 0.84),
              ],
              startPoint: .topLeading, endPoint: .bottomTrailing), in: Circle()
          )
          .overlay(Circle().strokeBorder(.black.opacity(0.07))).accessibilityHidden(true)
        VStack(alignment: .leading, spacing: 3) {
          Text(m.user).font(.custom("Geist", size: 13).weight(.medium)).lineLimit(1)
          Text(m.loading || !m.online ? status : m.paired ? m.profileLine : "On this Mac")
            .font(.custom("Geist", size: 11)).foregroundStyle(
              m.online ? Color.secondary : Color.orange
            )
            .lineLimit(2)
        }
      }.help(m.accountRole + " · " + m.profileLine + " · " + status)
        .accessibilityElement(children: .combine).accessibilityValue(status)
    }.padding(.horizontal, 19).padding(.bottom, shortWindow ? 10 : 26)
  }
  @ViewBuilder private var statusBanners: some View {
    if m.busy { ProgressView().controlSize(.small) }
    if !m.error.isEmpty {
      Label(m.error, systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
        .textSelection(.enabled)
    }
    if !m.status.isEmpty { Text(m.status).foregroundStyle(.secondary) }
  }
  @ViewBuilder private var primaryContent: some View {
    if m.showsCatalog {
      // Keep the split and search scroll container mounted through search toggles.
      CatalogSplit(m: m)
        .opacity(m.searching ? 0 : 1).allowsHitTesting(!m.searching)
        .disabled(m.searching).accessibilityHidden(m.searching)
        .overlay {
          ScrollViewReader { proxy in
            ScrollView {
              VStack(alignment: .leading, spacing: 24) {
                statusBanners
                if m.loading {
                  ProgressView("Opening workspace…")
                } else if !m.online {
                  Heading(
                    "Gateway unavailable",
                    "Check the selected workspace. Link will reconnect without resubmitting actions."
                  )
                  Button("Retry") { m.refresh() }.buttonStyle(.borderedProminent).controlSize(
                    .large)
                } else {
                  SearchResults(m: m)
                }
              }.frame(maxWidth: 760, alignment: .leading).padding(.horizontal, 36).padding(.top, 24)
                .padding(.bottom, 32).frame(maxWidth: .infinity)
            }.onChange(of: m.selection) { id in
              if m.searching && !id.isEmpty { proxy.scrollTo(id) }
            }
          }.opacity(m.searching ? 1 : 0).allowsHitTesting(m.searching)
            .disabled(!m.searching).accessibilityHidden(!m.searching)
        }
    } else {
      detail
    }
  }
  private var detail: some View {
    ScrollViewReader { proxy in
      ScrollView {
        VStack(alignment: .leading, spacing: 24) {
          statusBanners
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
    case .page(.connections): Starter(m: m)
    case .page(.skills): SkillsView(m: m)
    case .page(.agents): AgentsView(m: m)
    case .page(.approvals): ApprovalsView(m: m)
    case .page(.activity): ActivityView(m: m)
    case .page(.settings): SettingsView(m: m)
    case .page(.developer): DeveloperView(m: m)
    case .service(let id): ServiceView(m: m, id: id).equatable()
    case .review(let id): ReviewView(m: m, id: id)
    case .skill(let id): SkillView(m: m, id: id)
    case .agent(let id): AgentView(m: m, id: id)
    case .event(let id): EventView(m: m, id: id)
    case .setup(let step): SetupView(m: m, step: step)
    case .panel(let panel): LibraryView(m: m, panel: panel)
    }
  }
}

extension View {
  @ViewBuilder fileprivate func linkFocus(_ focus: FocusState<Bool>.Binding) -> some View {
    if #available(macOS 15.0, *) { self.searchFocused(focus) } else { self }
  }
}
