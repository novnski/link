import SwiftUI

struct SkillView: View {
  @ObservedObject var m: Workspace
  let skill: Record
  @State private var source = false
  private var ready: Bool {
    m.detail.text("key") == skill.id && m.detail.text("revision") == skill.text("revision")
      && m.detail["content"].present
  }
  var body: some View {
    VStack(alignment: .leading, spacing: 8) {
      HStack(spacing: 12) {
        Image(systemName: "doc.text").font(.system(size: 20, weight: .medium))
          .foregroundStyle(.purple).frame(width: 44, height: 44)
          .background(.purple.opacity(0.11), in: RoundedRectangle(cornerRadius: 11))
        VStack(alignment: .leading, spacing: 4) {
          Text(skill.skillTitle).font(.custom("Geist", size: 21).weight(.semibold))
            .accessibilityAddTraits(.isHeader).textSelection(.enabled)
          Text(skill.skillSource + " · " + skill.title).font(.callout).foregroundStyle(.secondary)
            .textSelection(.enabled)
        }
      }
      Text(skill.text("description")).foregroundStyle(.secondary)
        .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
    }
    .task(id: m.routeID + "/" + skill.id + "/" + skill.text("revision")) { m.loadSkill(skill) }
    if let problem = m.snapshot["skillsError"].value as? String {
      Text(problem).foregroundStyle(.orange)
    }
    if ready {
      let raw = m.detail.text("content")
      HStack(spacing: 8) {
        Button {
          m.copy(raw)
        } label: {
          Label("Copy", systemImage: "doc.on.doc")
        }
        .help("Copy the full SKILL.md file").controlID("copy-skill")
        if !m.paired && !m.choices.isEmpty && skill.id.hasPrefix("standalone/")
          && !m.library["shared"].flag
        {
          Button {
            m.copySource = m.detail
            m.open(.panel(.sharedCopy(skill.id)))
          } label: {
            Label("Share a copy", systemImage: "square.and.arrow.up")
          }.controlID("share-skill")
        }
        Spacer()
        Button(source ? "Read" : "View source") { source.toggle() }
          .controlID("toggle-source").help("Switch between formatted instructions and Markdown")
      }.buttonStyle(QuietAction())
      if m.technical || source {
        DetailFacts(items: [
          ("Key", skill.id), ("Revision", skill.text("revision")),
          ("Files", m.detail["files"].strings.joined(separator: ", ")),
        ])
      }
      let grants = skill["agents"].rows
      if !grants.isEmpty && !m.paired {
        Cluster(title: "Client access") {
          ForEach(grants) { row in
            if let agent = m.connected.first(where: { $0.id == row.id }) {
              if row.id != grants.first?.id { Divider().padding(.leading, 50) }
              HStack(spacing: 10) {
                ProductMark(id: MarkBook.client(agent.id), size: 26, name: agent.title)
                Text(agent.title)
                Spacer()
                Toggle(
                  agent.title,
                  isOn: Binding(
                    get: { row["enabled"].flag },
                    set: { m.chooseAgentGrant(agent, kind: "skill", key: skill.id, on: $0) })
                )
                .labelsHidden().toggleStyle(.switch).disabled(m.busy || !agent["revision"].present)
                .accessibilityLabel("Enable this skill for " + agent.title)
                .controlID("toggle-skill-" + skill.id + (grants.count > 1 ? "-" + agent.id : ""))
              }.padding(.horizontal, 14).padding(.vertical, 10)
            }
          }
        }
      }
      Divider()
      if source {
        CodeBlock(text: raw)
      } else {
        SkillDocument(content: raw).equatable()
      }
    } else if !m.error.isEmpty {
      Button("Reload instructions") { m.loadSkill(skill) }.buttonStyle(QuietAction())
    } else {
      ProgressView("Loading instructions…").controlSize(.small)
    }
  }
}

/// Preserve the original Markdown for copy and inspection. Render only text;
/// reading a skill must never load remote media or execute its instructions.
struct SkillDocument: View, Equatable {
  let content: String
  private enum Block {
    case heading(String, Int)
    case text(String)
    case bullet(String)
    case code(String)
  }
  private var blocks: [Block] {
    var lines = content.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n")[
      ...]
    if lines.first == "---", let end = lines.dropFirst().firstIndex(of: "---") {
      lines = lines.dropFirst(end + 1)
    }
    var result: [Block] = []
    var code: [String] = []
    var fence: String?
    for line in lines {
      let trimmed = line.trimmingCharacters(in: .whitespaces)
      if let delimiter = fence {
        if trimmed.hasPrefix(delimiter) {
          result.append(.code(code.joined(separator: "\n")))
          code = []
          fence = nil
        } else {
          code.append(line)
        }
      } else if trimmed.hasPrefix("```") || trimmed.hasPrefix("~~~") {
        fence = String(trimmed.prefix(3))
      } else if !trimmed.isEmpty {
        let depth = trimmed.prefix(while: { $0 == "#" }).count
        if depth > 0 && trimmed.dropFirst(depth).first == " " {
          result.append(.heading(String(trimmed.dropFirst(depth + 1)), depth))
        } else if ["- ", "* ", "+ "].contains(String(trimmed.prefix(2))) {
          result.append(.bullet(String(trimmed.dropFirst(2))))
        } else {
          result.append(.text(trimmed))
        }
      }
    }
    if !code.isEmpty { result.append(.code(code.joined(separator: "\n"))) }
    return result
  }
  private func inline(_ text: String) -> Text {
    let formatted = try? AttributedString(
      markdown: text, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace))
    return Text(formatted ?? AttributedString(text))
  }
  var body: some View {
    VStack(alignment: .leading, spacing: 9) {
      ForEach(Array(blocks.enumerated()), id: \.offset) { index, block in
        switch block {
        case .heading(let text, let level):
          inline(text).font(.system(size: level == 1 ? 18 : 15, weight: .semibold))
            .padding(.top, index == 0 ? 0 : 10).accessibilityAddTraits(.isHeader)
        case .text(let text): inline(text)
        case .bullet(let text):
          HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text("•").foregroundStyle(.secondary)
            inline(text)
          }
        case .code(let code): CodeBlock(text: code)
        }
      }
    }.font(.system(size: 14)).lineSpacing(3).textSelection(.enabled)
      .frame(maxWidth: .infinity, alignment: .leading)
      .environment(
        \.openURL,
        OpenURLAction { url in
          ["https", "http"].contains(url.scheme?.lowercased() ?? "") ? .systemAction : .discarded
        })
  }
}
