import SwiftUI

/// Management is a separate owner surface. The gateway returns a restricted
/// roster to delegated administrators and revalidates every individual edit.
struct TeamAdministration: View {
  @ObservedObject var m: Workspace
  @State private var tab = "Teams"
  @State private var team = ""
  @State private var service = ""
  @State private var member = ""
  @State private var profile = ""
  @State private var name = ""
  @State private var label = ""
  @State private var changes: [String: String] = [:]
  @State private var summary = Record()
  @State private var invitation = ""
  var groups: [String] { m.admin["groups"].strings }
  var people: [Record] {
    m.admin["members"].rows.filter { !$0["disabled"].flag && $0.text("role") != "owner" }
  }
  var services: [Record] { m.admin["services"].rows }
  var owner: Bool { m.admin["owner"].flag }
  var selected: String { groups.contains(team) ? team : (groups.first ?? "") }
  var body: some View {
    if m.canAdmin {
      Heading(
        "Team administration",
        "Change only this workspace. Personal services and client files stay private.")
      Picker("Manage", selection: $tab) {
        ForEach(
          owner ? ["Teams", "People", "Services", "Shared skills"] : ["Teams", "People"], id: \.self
        ) { name in Text(name) }
      }.pickerStyle(.segmented).labelsHidden()
        .onChange(of: tab) { _ in
          changes = [:]
          invitation = ""
          summary = Record()
          name = ""
        }
      if tab == "People" {
        peoplePanel
      } else {
        if tab == "Teams" { creator }
        if !groups.isEmpty {
          Picker(
            "Team",
            selection: Binding(
              get: { selected },
              set: {
                team = $0
                changes = [:]
              })
          ) {
            ForEach(groups, id: \.self) { Text($0) }
          }
          if tab == "Teams" { membership }
          if tab == "Services" && owner { servicePanel }
          if tab == "Shared skills" && owner { skillPanel }
        } else {
          Text("Create a team to get started.").foregroundStyle(.secondary)
        }
      }
      if m.library["console"].present {
        Button("Open review queue and team activity in the web console") { m.openConsole() }
      }
    } else {
      Text("Team administration is unavailable on this profile.")
    }
  }
  var creator: some View {
    let person = tab == "People"
    return HStack {
      TextField(person ? "New member name" : "New team name", text: $name).textFieldStyle(
        .roundedBorder)
      Button(person ? "Add person" : "Create team") {
        review(["change": person ? "person" : "group", person ? "member" : "group": name])
      }.disabled(name.isEmpty || m.busy).controlID("create-team-entry")
    }
  }
  var membership: some View {
    Cluster(title: "Members") {
      if people.isEmpty { Text("Add a person to this workspace first.").padding(14) }
      ForEach(people.indices, id: \.self) { i in
        let person = people[i]
        let member = person.text("subject")
        let joined = person["groups"].strings.contains(selected)
        HStack {
          Text(member)
          Spacer()
          if owner {
            Button(joined ? "Remove" : "Add") {
              review(["change": joined ? "leave" : "join", "member": member, "group": selected])
            }.controlID("membership-" + member)
          } else {
            Text(joined ? "Member" : "").foregroundStyle(.secondary)
          }
        }.padding(13)
      }
    }
  }
  @ViewBuilder var peoplePanel: some View {
    creator
    if !people.isEmpty {
      let who = people.first(where: { $0.text("subject") == member }) ?? people[0]
      let subject = who.text("subject")
      Picker(
        "Person",
        selection: Binding(
          get: { subject },
          set: {
            member = $0
            summary = Record()
            invitation = ""
          })
      ) {
        ForEach(people.indices, id: \.self) { i in
          Text(people[i].text("subject")).tag(people[i].text("subject"))
        }
      }
      Facts(
        "", [("Role", who.text("role")), ("Teams", who["groups"].strings.joined(separator: ", "))])
      if owner {
        Button("Preview access") {
          m.perform("library", ["action": "effective", "member": subject], reload: false) {
            summary = $0
          }
        }
        if summary["services"].present {
          ForEach(summary["services"].rows) { s in
            Facts(s.title, s["tools"].rows.map { ($0.text("name"), ruleName($0.text("effect"))) })
          }
          Text("Skills · " + summary["skills"].strings.joined(separator: ", ")).textSelection(
            .enabled)
          Text(
            "These are organization grants. The provider, profile and device can restrict access further."
          ).foregroundStyle(.secondary)
        }
        if !m.admin["legacyProfiles"].strings.isEmpty {
          Picker("Invitation profile", selection: $profile) {
            Text("Choose a profile").tag("")
            ForEach(m.admin["legacyProfiles"].strings, id: \.self) { Text($0) }
          }
          Button("Create one-time invitation") {
            m.perform(
              "library", ["action": "invite", "member": subject, "profile": profile], reload: false
            ) { invitation = $0.text("invite") }
          }.disabled(profile.isEmpty || m.busy)
          if !invitation.isEmpty {
            Button("Copy invitation code") {
              m.copy(invitation)
              invitation = ""
            }
            Text("Share the code privately. It expires after ten minutes.").foregroundStyle(
              .secondary)
          }
        }
      }
    }
  }
  @ViewBuilder var servicePanel: some View {
    if services.isEmpty {
      Text("Add a service to the gateway first.")
    } else {
      let item = services.first(where: { $0.id == service }) ?? services[0]
      Picker(
        "Service",
        selection: Binding(
          get: { item.id },
          set: {
            service = $0
            changes = [:]
            label = ""
          })
      ) {
        ForEach(services) { svc in Text(svc.title).tag(svc.id) }
      }
      if item.text("mode").isEmpty {
        if item["oauth"].flag {
          Button("Require individual sign-in") {
            review(["change": "delivery", "address": item.id, "mode": "individual"])
          }
        }
        HStack {
          TextField("Dedicated company account label", text: $label).textFieldStyle(.roundedBorder)
          Button("Provision shared identity") {
            review(["change": "delivery", "address": item.id, "mode": "shared", "label": label])
          }.disabled(label.isEmpty)
        }
      } else {
        Text(
          item.text("mode") == "individual"
            ? "Each employee signs in separately."
            : "Company account · " + item.text("accountLabel"))
      }
      Cluster(title: "Tool permissions") {
        if item["tools"].rows.isEmpty { Text("Refresh tools before assigning access.").padding(13) }
        ForEach(item["tools"].rows) { tool in
          let path = tool.text("path")
          Picker(
            titleForTool(tool.text("name")),
            selection: Binding(
              get: { changes[path] ?? rule("tool", String(path.dropFirst(6))) },
              set: { changes[path] = $0 })
          ) {
            ForEach(["none", "allow", "ask", "deny"], id: \.self) { Text(ruleName($0)) }
          }.padding(12)
        }
      }
      Text(
        "Blocked wins across teams. Needs approval takes precedence over Allowed. No grant leaves permissions from other teams intact."
      ).foregroundStyle(.secondary)
      Button("Review changes") {
        let pairs = item["tools"].rows.map { t -> (String, String) in
          let path = t.text("path")
          return (path, changes[path] ?? rule("tool", String(path.dropFirst(6))))
        }
        let details = pairs.filter { changes[$0.0] != nil }.map {
          String($0.0.split(separator: ".").last ?? "") + " → " + ruleName($0.1)
        }.joined(separator: "\n")
        review(
          [
            "change": "rules", "address": item.id, "group": selected,
            "tools": Dictionary(uniqueKeysWithValues: pairs),
          ], details)
      }.disabled(changes.isEmpty || m.busy)
    }
  }
  var skillPanel: some View {
    Cluster(title: "Team instructions") {
      if m.admin["skills"].rows.isEmpty {
        Text("Publish a skill before choosing its audience.").padding(12)
      }
      ForEach(m.admin["skills"].rows) { s in
        let grant = rule("skill", "standalone/" + s.text("name")) != "allow"
        HStack {
          Text(s.title)
          Spacer()
          Button(grant ? "Share" : "Remove") {
            review(["change": "skill", "name": s.title, "group": selected, "grant": grant])
          }
        }.padding(12)
      }
    }
  }
  func rule(_ type: String, _ item: String) -> String {
    m.admin["rules"].rows.first {
      $0.text("principal") == "group:" + selected && $0.text("kind") == type
        && $0.text("target") == item
    }?.text("effect") ?? "none"
  }
  func ruleName(_ value: String) -> String {
    ["allow": "Allowed", "deny": "Blocked", "ask": "Needs approval"][value] ?? "No grant"
  }
  func review(_ body: [String: Any], _ details: String = "") {
    var payload = body
    payload["action"] = "team"
    m.perform("library", payload, reload: false) { response in
      let impact = response["impact"]
      var lines = [details]
      if impact.present {
        for (name, key) in [
          ("Loses services", "lostServices"), ("Loses skills", "lostSkills"),
          ("Retains services", "retainedServices"), ("Retains skills", "retainedSkills"),
        ] {
          let items = impact[key].strings
          lines.append(name + " · " + (items.isEmpty ? "None" : items.joined(separator: ", ")))
        }
      }
      lines.append("Personal items stay private. Affected pending requests require fresh review.")
      payload["confirm"] = response.text("confirm")
      m.decision = DecisionPrompt(
        response.text("preview"), lines.filter { !$0.isEmpty }.joined(separator: "\n"),
        "Save changes"
      ) {
        m.perform("library", payload) { _ in
          name = ""
          changes = [:]
          label = ""
          summary = Record()
          m.openAdmin()
          m.status = "Changes saved"
        }
      }
    }
  }
}

struct ShareInstructions: View {
  @ObservedObject var m: Workspace
  let key: String
  @State private var remote = ""
  @State private var audience = ""
  @State private var target = Record()
  var body: some View {
    let skill = m.skills.first { $0.id == key }
    Heading(
      "Share a copy",
      "Choose a paired workspace and review its audience. Your original stays private.")
    if target["groups"].strings.isEmpty {
      Cluster(title: "Paired workspaces") {
        ForEach(m.choices) { choice in
          IdentityRow(
            icon: "generic", title: choice.title, detail: "Profile · " + choice.text("profile"),
            fallback: "person.2"
          ) {
            remote = choice.title
            m.perform("share-target", ["remote": choice.title], reload: false) { result in
              target = result
              audience = result["groups"].strings.first ?? ""
            }
          }.controlID("share-to-" + choice.title).disabled(m.busy)
        }
      }
    } else {
      HStack {
        Text(remote + " · " + target.text("subject")).fontWeight(.medium)
        Spacer()
        Button("Change workspace") {
          target = Record()
          audience = ""
          remote = ""
        }.disabled(m.busy)
      }
    }
    if let skill, !target["groups"].strings.isEmpty {
      Picker("Team", selection: $audience) {
        ForEach(target["groups"].strings, id: \.self) { g in Text(g).tag(g) }
      }
      Text(
        "Only SKILL.md will be sent. Check for private information below. Attachments and client files stay here."
      ).foregroundStyle(.secondary)
      CodeBlock(text: m.copySource.text("content"))
      Button("Review copy") {
        let body = [
          "remote": remote, "team": audience, "key": key, "revision": m.copySource.text("revision"),
          "workspace": target.text("workspace"), "pairing": target.text("pairing"),
        ]
        m.decision = DecisionPrompt(
          "Share a copy of " + skill.title + "?",
          "Submit SKILL.md to " + audience + " on " + remote
            + " for independent review. The original stays private.", "Submit for review"
        ) {
          m.perform("share", body, reload: false) { _ in
            m.go(.skills)
            m.status = "Copy submitted for independent review."
          }
        }
      }.disabled(
        m.busy || audience.isEmpty || m.copySource.text("revision") != skill.text("revision")
      ).buttonStyle(.borderedProminent).controlID("review-copy")
    }
  }
}

/// Exists only on the device. A selected work row opens after a new
/// authenticated workspace read. Neither server receives the other's rows.
struct CombinedCatalog: View {
  @ObservedObject var m: Workspace
  let alias: String
  @State private var scope = 0
  @State private var type = 0
  @State private var query = ""
  @State private var unavailable = false
  var body: some View {
    let team = m.pairedCatalog
    Heading(
      "Personal + " + alias, "Browse on this computer. Opening an item selects its workspace.")
    HStack {
      Picker("Browse", selection: $type) {
        Text("Connections").tag(0)
        Text("Skills").tag(1)
      }.pickerStyle(.segmented).labelsHidden()
      Spacer()
      Picker("Show", selection: $scope) {
        Text("All").tag(0)
        Text("Personal").tag(1)
        Text(alias).tag(2)
      }.labelsHidden().frame(maxWidth: 180)
    }
    TextField("Search this view", text: $query).textFieldStyle(.roundedBorder)
    if scope != 1 {
      if team.text("remote") == alias && m.online && !m.paired && !m.library["shared"].flag {
        section("From " + alias, team[type == 0 ? "services" : "skills"].rows, work: true)
      } else if unavailable {
        Text("Work access unavailable. Check the connection or pairing.").foregroundStyle(
          .secondary)
        Button("Try again") { m.browse(alias) }
      } else {
        ProgressView("Checking work access")
      }
    }
    if scope != 2 { section("Personal", type == 0 ? m.services : m.skills, work: false) }
    Color.clear.frame(height: 0).task(id: alias) {
      while !Task.isCancelled {
        if m.pairedCatalog.present || unavailable {
          do { try await Task.sleep(nanoseconds: 5_000_000_000) } catch { return }
        }
        guard !Task.isCancelled, m.route == .panel(.together(alias)), m.online, !m.paired,
          !m.library["shared"].flag
        else { return }
        do {
          let index = try await Gateway(target: "local").send("browse", ["remote": alias])
          guard !Task.isCancelled, m.route == .panel(.together(alias)), m.online else { return }
          m.pairedCatalog = index
          unavailable = false
        } catch {
          guard !Task.isCancelled, m.route == .panel(.together(alias)) else { return }
          m.pairedCatalog = Record()
          unavailable = true
        }
      }
    }
  }
  func section(_ title: String, _ records: [Record], work: Bool) -> some View {
    let items = records.filter { query.isEmpty || $0.title.localizedCaseInsensitiveContains(query) }
    let skill = type == 1
    return Cluster(title: title) {
      if items.isEmpty {
        Text(query.isEmpty ? "No visible items." : "No matches.").foregroundStyle(.secondary)
          .padding(14)
      }
      ForEach(items) { row in
        if row.id != items.first?.id { Divider().padding(.leading, 60) }
        IdentityRow(
          icon: row.mark, title: row.title,
          detail: skill
            ? row.text("description") : work ? row.text("account") : row.providerIdentity,
          caption: skill ? "Available" : work ? row.text("status") : row.connectionState,
          fallback: skill ? "doc.text" : "server.rack"
        ) {
          let destination: Route = skill ? .skill(row.id) : .service(row.id)
          if work {
            m.switchTo(alias, inspect: destination, expected: m.pairedCatalog["identity"])
          } else {
            m.open(destination)
          }
        }.controlID((work ? "work-" : "personal-") + (skill ? "skill-" : "service-") + row.id)
      }
    }
  }
}
