import SwiftUI

struct ApprovalsView: View {
  @ObservedObject var m: Workspace
  var body: some View {
    Heading(
      m.pending.isEmpty ? "No pending approvals" : "Approvals",
      m.pending.isEmpty
        ? "New requests will appear here." : "Review what each agent wants to do before it runs.")
    if !m.pending.isEmpty {
      Cluster(title: "Waiting for you") {
        ForEach(m.pending) { p in
          if p.id != m.pending.first?.id { Divider().padding(.leading, 64) }
          Jump(
            symbol: "checkmark.shield", tint: .orange, name: p.text("title"),
            detail: p.text("summary"), caption: "Review"
          ) { m.open(.review(p.id)) }
          .id(p.id).selected(m.selection == p.id)
        }
      }
    }
    if !m.paired {
      Button("Review remembered permissions") {
        m.developer = .grants
        m.go(.developer)
      }
    }
  }
}

struct ReviewView: View {
  @ObservedObject var m: Workspace
  let id: String
  @State private var more = false
  @State private var scope = "once"
  private func who(_ r: Record) -> String {
    let context = r["context"]
    if context["subject"].present {
      return context.text("subject") + " requested this through "
        + context.text("device", "a paired device") + "."
    }
    if context["profile"].present { return "Requested through " + context.text("profile") + "." }
    return m.paired
      ? "Requested through your paired device." : "Requested through the local gateway."
  }
  private func fields(_ r: Record) -> [(String, String)] {
    let fields = r["input"].fields
    var facts = [(String, String)]()
    for k in fields.keys.sorted() where !["title", "body"].contains(k) {
      facts.append((titleForTool(k), Record(fields[k]).pretty))
    }
    let accounts = r["context"]["accounts"].strings
    if !accounts.isEmpty { facts.append(("Post as", accounts.joined(separator: ", "))) }
    return facts
  }
  var body: some View {
    if let p = m.pending.first(where: { $0.id == id }) {
      let values = p["input"]
      let answer = p.text("status") == "input-required"
      Heading(p.text("title"), who(p))
      Facts("Request details", fields(p))
      if values["title"].present || values["body"].present {
        Cluster(
          title: p.text("tool").lowercased().contains("issue") ? "Issue preview" : "Request preview"
        ) {
          VStack(alignment: .leading, spacing: 8) {
            Text(values.text("title")).font(.system(size: 16, weight: .semibold))
            Text(values.text("body")).foregroundStyle(.secondary)
          }.textSelection(.enabled).padding(17)
        }
      }
      if answer {
        CodeBlock(text: p["schema"].pretty)
        if !m.paired { JSONEditor(title: "Your answer", text: $m.input) }
      } else if values.text("visibility") == "public" {
        Label("This request marks the content as public.", systemImage: "globe").foregroundStyle(
          .orange)
      } else if !p.text("message").isEmpty {
        Label(
          p.text("message").hasPrefix("Run tools.")
            ? "Approval runs this action with the current provider account." : p.text("message"),
          systemImage: "exclamationmark.triangle"
        ).foregroundStyle(.orange)
      }
      DisclosureGroup("Tool details", isExpanded: $more) {
        Facts(
          "",
          [
            ("Tool", p.text("target")), ("Request", p.id),
            ("Permission", answer ? "Input required" : "Review required"),
          ])
        if p["input"].present { CodeBlock(text: p["input"].pretty) }
      }.onAppear { more = m.technical }
      if m.paired {
        Text("Use a separate reviewer session to approve this request.").foregroundStyle(.secondary)
        Button("Open browser console") { m.openConsole() }
      } else {
        ViewThatFits(in: .horizontal) {
          HStack(spacing: 12) {
            choices(p, answer)
            Spacer()
            Text("You’ll confirm on the next screen.").foregroundStyle(.secondary).font(.callout)
          }
          HStack { choices(p, answer) }
        }.controlSize(.large).disabled(m.busy)
      }
    } else {
      Heading("Request no longer available", "It has already been answered or expired.")
    }
  }
  @ViewBuilder func choices(_ p: Record, _ answer: Bool) -> some View {
    Button(answer ? "Submit answer" : "Allow once") { m.ask(p) }.buttonStyle(.borderedProminent)
      .controlID("allow-once")
    Button("Decline") { m.ask(p, action: "decline") }.controlID("decline")
    Menu("More") {
      if !answer {
        Button("Allow for session") { m.ask(p, scope: "session") }
        Button("Always allow for this deployment") { m.ask(p, scope: "always") }
      }
      Button("Cancel request") { m.ask(p, action: "cancel") }
    }.fixedSize()
  }
}
