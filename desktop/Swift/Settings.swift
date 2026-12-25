import SwiftUI

struct SettingsView: View {
  @ObservedObject var m: Workspace
  @State private var shortcuts = false
  private let pages: [Page] = [.connections, .skills, .agents, .home, .approvals, .activity]
  var body: some View {
    VStack(alignment: .leading, spacing: 21) {
      Cluster(title: "General") {
        SettingsRow("Appearance") {
          Picker("Appearance", selection: $m.theme) {
            ForEach(["System", "Light", "Dark"], id: \.self) { Text($0) }
          }.pickerStyle(.segmented).labelsHidden().frame(width: 208)
        }
        rule
        SettingsRow("Open Link to", "The first page shown when the app starts.") {
          Picker("Start page", selection: $m.startPage) {
            ForEach(pages, id: \.self) { page in Text(page.rawValue).tag(page) }
          }.labelsHidden().frame(width: 154).controlID("start-page")
        }
      }
      Cluster(title: "Library") {
        setting(
          "Compact lists", "Fit more connections, tools, skills and clients in the window.",
          $m.compactRows, "compact-rows")
        rule
        setting(
          "Show connections needing attention first",
          "Move sign-in issues and changed tools to the top.",
          $m.attentionFirst, "attention-first")
        rule
        setting(
          "Use original tool names", "Show the provider’s names instead of formatted titles.",
          $m.rawToolNames, "raw-tool-names")
        rule
        setting(
          "Show technical details",
          "Show full paths and expand connection details in this workspace. Shared with the terminal.",
          Binding(get: { m.technical }, set: { m.setDetails($0) }), "technical-preference"
        )
        .disabled(!m.online || m.busy)
      }
      Cluster(title: "Workspace") {
        SettingsRow("Active profile", m.paired ? m.user + " · " + m.profileLine : "On this Mac") {
          if m.choices.isEmpty && !m.paired {
            Text("Personal").foregroundStyle(.secondary)
          } else {
            Picker("Profile", selection: Binding(get: { m.target }, set: { m.switchTo($0) })) {
              Text("Personal").tag("local")
              ForEach(m.choices) { v in Text(v.title + " · " + v.text("profile")).tag(v.title) }
            }.labelsHidden().frame(maxWidth: 210).disabled(m.busy)
          }
        }
        if !m.endpoint.isEmpty {
          rule
          SettingsRow("Gateway", m.endpoint) {
            Button {
              m.copy(m.endpoint)
            } label: {
              Label("Copy", systemImage: "doc.on.doc")
            }
            .buttonStyle(QuietAction()).controlID("copy-gateway")
          }
        }
        if m.online && (!m.paired || m.canAdmin) {
          rule
          VStack(alignment: .leading, spacing: 8) {
            if !m.paired {
              Button("Add work access…") { m.open(.panel(.pair)) }.controlID("pair-workspace")
              if !m.library["shared"].flag {
                ForEach(m.choices) { c in
                  Button("Browse Personal + " + c.title) { m.browse(c.title) }.controlID(
                    "browse-" + c.title)
                }
              }
            }
            if m.canAdmin {
              Button("Team administration") { m.openAdmin() }.controlID("open-admin")
            }
          }.frame(maxWidth: .infinity, alignment: .leading).buttonStyle(QuietAction()).disabled(
            m.busy
          )
          .padding(.horizontal, 15).padding(.vertical, 12)
        }
      }
      DisclosureGroup("Keyboard shortcuts", isExpanded: $shortcuts) {
        ShortcutList(m: m).padding(.top, 10)
      }.font(.headline).padding(.horizontal, 3)
      HStack {
        Text("Link " + m.snapshot.text("version")).foregroundStyle(.secondary)
        Spacer()
        Button("Artwork and font licenses") { m.open(.panel(.licenses)) }.buttonStyle(.link)
      }.font(.callout).padding(.horizontal, 2)
    }.frame(maxWidth: 680, alignment: .leading)
  }
  private var rule: some View { Divider().padding(.horizontal, 15) }
  private func setting(_ label: String, _ note: String, _ value: Binding<Bool>, _ id: String)
    -> some View
  {
    SettingsRow(label, note) {
      Toggle(label, isOn: value).toggleStyle(.switch).labelsHidden().accessibilityLabel(label)
        .controlID(id)
    }
  }
}

private struct SettingsRow<Control: View>: View {
  let title: String
  let note: String
  @ViewBuilder let control: () -> Control
  init(_ title: String, _ note: String = "", @ViewBuilder control: @escaping () -> Control) {
    self.title = title
    self.note = note
    self.control = control
  }
  var body: some View {
    HStack(alignment: .center, spacing: 16) {
      VStack(alignment: .leading, spacing: 4) {
        Text(title).font(.system(size: 13, weight: .medium))
        if !note.isEmpty {
          Text(note).font(.callout).foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
        }
      }.frame(maxWidth: .infinity, alignment: .leading)
      control()
    }.frame(minHeight: 28).padding(.horizontal, 15).padding(.vertical, 11)
  }
}

struct ShortcutList: View {
  @ObservedObject var m: Workspace
  var body: some View {
    DetailFacts(items: [
      ("Navigate", "1–7 · Arrows · Return · Esc"), ("Search", "⌘F · ⌘K · /"),
      ("Copy path", "⇧⌘C"), ("Edit access", "⌘P · 1–4 · Return"),
      ("Reload", "⌘R"), ("Refresh tools", "⇧⌘R"),
      (m.paired ? "Browser console" : "Developer Tools", "⌘J"), ("Settings", "⌘,"),
    ])
  }
}
