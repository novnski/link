import AppKit
import SwiftUI

func seenTime(_ entry: Record) -> String {
  Date(timeIntervalSince1970: Double(entry["timeMs"].number) / 1000)
    .formatted(date: .abbreviated, time: .shortened)
}

extension Workspace {
  func saveConnection() {
    var body = setup.target
    body["preview"] = setup.preview.value
    body["register"] = setup.preview.text("registration") == "dynamic"
    let current = route
    perform("save", body) { [weak self] data in
      guard let self else { return }
      record("Connection saved", setup.service)
      guard route == current else { return }
      setup.saved = data
      go(.connections)
      open(.setup(5))
    }
  }
  func testConnection(_ s: Record) {
    var payload: [String: Any] = ["action": "probe", "address": s.id]
    if s["generation"].present { payload["generation"] = s["generation"].value }
    let current = route
    perform("library", payload, reload: false) { [weak self] data in
      guard let self, route == current, data.text("address") == s.id else { return }
      result = data
      record("Connection tested", s.title + " · " + String(data["toolCount"].number) + " tools")
      open(.panel(.probe(s.id)))
    }
  }
  func saveIcon(_ icon: String, address: String) {
    guard let selected = service(address) else {
      error = "Reopen the selected service."
      return
    }
    let expected = ["generation": selected["generation"].value, "icon": selected["icon"].value]
    perform("library", ["action": "icon", "address": address, "icon": icon, "expected": expected]) {
      [weak self] _ in
      guard let self, route == .panel(.icon(address)) else { return }
      back()
      status = "Icon updated"
    }
  }
  func saveSkill() {
    let body = [
      "action": "write-skill", "name": draftName, "description": draftDescription,
      "text": draftInstructions,
    ]
    perform("library", body) { [weak self] response in
      guard let self else { return }
      let msg =
        response["pending"].flag
        ? "Awaiting independent review" : "Skill saved · Available on demand"
      record(msg, draftName)
      draftName = ""
      draftDescription = ""
      draftInstructions = ""
      go(.skills)
      status = msg
    }
  }
  func openAdmin(afterSave: Bool = false) {
    guard online, canAdmin, !afterSave || route == .panel(.administration) else { return }
    read("library", ["action": "admin"]) { [weak self] record in
      guard let self, canAdmin else { return }
      admin = record
      if afterSave {
        status = "Changes saved"
      } else {
        open(.panel(.administration))
      }
    }
  }
}
struct ProviderShortcut: View {
  @ObservedObject var m: Workspace
  let provider: Record
  var body: some View {
    Button {
      m.setup = Setup()
      m.discover(
        ["slug": provider.title.lowercased(), "preset": provider.title], name: provider.title)
    } label: {
      HStack(spacing: 10) {
        ProductMark(id: provider.title.lowercased(), size: 32)
        Text(provider.title).font(.custom("Geist", size: 14).weight(.medium))
        Spacer(minLength: 0)
        Image(systemName: "chevron.right").font(.caption).foregroundStyle(.secondary)
      }.contentShape(Rectangle()).padding(12).background(
        .background, in: RoundedRectangle(cornerRadius: 10)
      )
      .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.primary.opacity(0.11)))
    }.buttonStyle(.plain).disabled(m.busy).controlID("preset-" + provider.title.lowercased())
  }
}

struct Starter: View {
  @ObservedObject var m: Workspace
  var body: some View {
    VStack(spacing: 19) {
      if m.paired {
        Heading(
          "No connections here", "Ask your workspace owner about access or switch to Personal.")
        Button("Personal connections") { m.switchTo("local") }
      } else {
        HStack(spacing: -5) {
          ProductMark(id: "github", size: 46).rotationEffect(.degrees(-9))
          ProductMark(id: "slack", size: 50).zIndex(1)
          ProductMark(id: "notion", size: 46).rotationEffect(.degrees(9))
        }
        Text("Connect your first app").font(.custom("Geist", size: 27).weight(.semibold)).tracking(
          -0.85
        ).accessibilityAddTraits(.isHeader)
        Text("Add a service and test it here. You can connect a client later.").foregroundStyle(
          .secondary
        ).multilineTextAlignment(.center)
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 174), spacing: 12)], spacing: 12) {
          ForEach(Array(m.snapshot["presets"].rows.prefix(6))) { p in
            ProviderShortcut(m: m, provider: p)
          }
        }.padding(.top, 11)
        HStack {
          Rectangle().fill(.quaternary).frame(height: 1)
          Text("or").foregroundStyle(.secondary)
          Rectangle().fill(.quaternary).frame(height: 1)
        }.frame(maxWidth: 240)
        HStack {
          Button {
            m.setup = Setup()
            m.open(.setup(0))
          } label: {
            Label("Paste an MCP address", systemImage: "link")
          }.controlSize(.large).controlID("paste-address")
          Button("All services") { m.beginSetup() }.controlSize(.large).controlID("start-setup")
        }
        Button("How does Link work?") { m.go(.settings) }.buttonStyle(.link)
      }
    }.frame(maxWidth: 680).padding(.top, 36).frame(maxWidth: .infinity)
  }
}
struct SaveProvider: View {
  @ObservedObject var m: Workspace
  var body: some View {
    let p = m.setup.preview
    let server = m.setup.target["endpoint"] as? String ?? p.text("endpoint")
    let dynamic = p.text("registration") == "dynamic"
    Heading("Review connection", "Save and test the service directly in Link.")
    HStack(spacing: 14) {
      ProductMark(id: MarkBook.recognize(server), size: 45)
      Text(m.setup.service).font(.title2.bold())
    }
    Facts(
      "Provider",
      [
        ("Endpoint", server), ("Issuer", p.text("issuer")),
        ("Registration", p.text("registration")),
        ("Scope", p.text("scope")),
        ("Discovered", p["toolCount"].present ? "\(p["toolCount"].number) tools" : ""),
      ])
    if !server.hasPrefix("https://") && !server.hasPrefix("http://") {
      Label(
        "Saving starts this local program for discovery. Use a program you trust.",
        systemImage: "exclamationmark.triangle"
      ).foregroundStyle(.orange)
    }
    if p.text("registration") == "manual" {
      Text(
        "This provider requires private registration. Register it on the operator computer, then choose the saved connection."
      )
    } else {
      if dynamic {
        Text("Register & save creates an OAuth client with this provider. Sign in separately.")
          .foregroundStyle(.secondary)
      }
      Text("Saving a service does not change any client configuration.").foregroundStyle(.secondary)
      HStack {
        Button(dynamic ? "Register & save" : "Save connection") { m.saveConnection() }
          .buttonStyle(.borderedProminent).controlID("save-connection")
        Button("Client setup…") { m.open(.setup(2)) }.controlID("optional-client")
        Button("Go back") { m.back() }
      }.disabled(m.busy).controlSize(.large)
    }
  }
}
struct SavedProvider: View {
  @ObservedObject var m: Workspace
  var body: some View {
    Heading("Connection saved", "You can use this service without setting up a client.")
    if let s = m.service(m.setup.saved.text("address")) {
      HStack(spacing: 14) {
        ProductMark(id: s.mark, size: 45)
        Text(s.title).font(.title2.bold())
      }
      Facts("", [("Status", s.connectionState), ("Available tools", String(s.availableCount))])
      if m.setup.saved["discoveryFailed"].flag {
        Text("Discovery failed. Review the program and refresh the catalog.").foregroundStyle(
          .orange)
      }
      HStack {
        if s.loginNeeded {
          Button("Sign in") {
            m.open(.service(s.id))
            m.renew(s, mode: "browser")
          }.buttonStyle(.borderedProminent).controlID("sign-in-saved")
        } else {
          Button("Test connection") { m.testConnection(s) }.buttonStyle(.borderedProminent)
            .controlID("test-saved")
        }
        Button("View connection") { m.open(.service(s.id)) }
        Button("Done") { m.go(.connections) }
      }.controlSize(.large).disabled(m.busy)
    } else {
      Button("Reload") { m.refresh() }
    }
  }
}

struct LibraryView: View {
  @ObservedObject var m: Workspace
  let panel: LibraryPanel
  var body: some View {
    switch panel {
    case .manual: ManualSetup(m: m)
    case .guides: guides
    case .activity: observed
    case .icon(let id): MarkPicker(m: m, address: id)
    case .newSkill: createSkill
    case .pair: PairWorkspace(m: m)
    case .probe(let id): probe(id)
    case .access(let id): access(id)
    case .licenses: licenses
    case .administration: TeamAdministration(m: m)
    case .sharedCopy(let key): ShareInstructions(m: m, key: key)
    case .together(let name): CombinedCatalog(m: m, alias: name)
    }
  }
  private var guides: some View {
    Group {
      Heading(
        "Setup guides",
        "Review a configuration plan for a compatible app. No file changes until you confirm.")
      Button("Any MCP client") { m.open(.panel(.manual)) }
      Cluster(title: "Setup shortcuts") {
        ForEach(m.agents) { client in
          IdentityRow(
            icon: MarkBook.client(client.id), title: client.title,
            detail: client["conflict"].flag
              ? "Review the existing entry before connecting." : "Use a scoped Link configuration.",
            caption: client["active"].flag ? "Configured" : "Setup", fallback: "display"
          ) {
            if client["active"].flag {
              m.open(.agent(client.id))
            } else {
              m.setup = Setup()
              m.setup.agent = client.id
              m.setup.agentName = client.title
              m.open(.setup(1))
            }
          }.controlID("guide-" + client.id)
          if client.id != m.agents.last?.id { Divider() }
        }
      }
    }
  }
  private var observed: some View {
    let r = m.result
    return VStack(alignment: .leading, spacing: 16) {
      Heading(
        r.text("name", "Unknown client"),
        "Client information is self-reported. It cannot grant access.")
      Facts(
        "Recent request",
        [
          ("Request", r.text("operation")), ("Transport", r.text("transport")),
          ("Version", r.text("version")), ("When", seenTime(r)),
          ("Signed in as", r.text("subject", "Local")), ("Profile", r.text("profile", "Default")),
          ("Device", r.text("device")),
        ])
    }
  }
  @ViewBuilder private var createSkill: some View {
    if m.canPublish {
      Heading("New skill", "Write the instructions you want an agent to follow.")
      TextField("Short name", text: $m.draftName).textFieldStyle(.roundedBorder)
      TextField("Description", text: $m.draftDescription).textFieldStyle(.roundedBorder)
      Text("Instructions").font(.headline)
      TextEditor(text: $m.draftInstructions).frame(minHeight: 160).padding(10)
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.primary.opacity(0.2)))
        .accessibilityLabel("Instructions")
      Text("Available on demand. Tool access is set separately.").foregroundStyle(.secondary)
      Button(m.library["shared"].flag ? "Submit for review" : "Save skill") { m.saveSkill() }
        .disabled(
          m.busy || m.draftName.isEmpty || m.draftInstructions.isEmpty || m.draftDescription.isEmpty
        )
        .buttonStyle(.borderedProminent).controlSize(.large).controlID("save-skill")
    }
  }
  @ViewBuilder func probe(_ id: String) -> some View {
    if let s = m.service(id), m.result.text("address") == id {
      Heading("Connection test", s.title + " · " + s.providerIdentity)
      Facts(
        "",
        [
          ("Discovery", "Passed"), ("Run by", "Link’s built-in check"),
          ("External clients required", "None"),
        ])
      if m.result["firstDiscovery"].flag {
        Text("This list is a preview. Choose Refresh tools on the connection to save it.")
          .foregroundStyle(.secondary)
      }
      Cluster(title: m.result["firstDiscovery"].flag ? "Discovered tools" : "Available tools") {
        ForEach(m.result["tools"].rows) { tool in
          HStack {
            Image(systemName: "checkmark.circle")
            Text(titleForTool(tool.text("name")))
            Spacer()
            PolicyPill(mode: tool.text("policy"))
          }.padding(13)
        }
      }
      Text("No tool was executed. This check does not count as client activity.").foregroundStyle(
        .secondary)
      HStack {
        Button("Done") { m.go(.connections) }.controlID("probe-done")
        Button("View connection") { m.open(.service(id)) }
        Button("Client setup") { m.go(.agents) }
      }.controlSize(.large)
    } else {
      Text("This connection changed. Run the check again.")
    }
  }
  @ViewBuilder func access(_ id: String) -> some View {
    if let s = m.service(id) {
      Heading("Test access", s.title + " · " + s.providerIdentity)
      Text(
        "These are Link’s effective permissions. Your provider and profile may restrict them further."
      )
      Button("Check provider access") { m.testConnection(s) }.disabled(s.loginNeeded || m.busy)
      ForEach(s["tools"].rows) { t in ToolRow(m: m, s: s, t: t).equatable() }
    }
  }
  @ViewBuilder private var licenses: some View {
    if let url = Bundle.main.url(forResource: "NOTICE", withExtension: "txt"),
      let text = try? String(contentsOf: url, encoding: .utf8)
    {
      Heading("Artwork and font licenses", "Bundled resources")
      Text(text).textSelection(.enabled).font(.body.monospaced())
    }
  }
}
struct PolicyPill: View {
  let mode: String
  @Environment(\.colorScheme) private var scheme
  var body: some View {
    let ink: Color =
      switch mode {
      case "approve":
        scheme == .dark
          ? Color(red: 0.47, green: 0.88, blue: 0.68) : Color(red: 0.03, green: 0.40, blue: 0.25)
      case "ask":
        scheme == .dark
          ? Color(red: 1, green: 0.79, blue: 0.50) : Color(red: 0.55, green: 0.27, blue: 0)
      default: Color.primary.opacity(0.72)
      }
    let tint: Color = mode == "approve" ? .green : mode == "ask" ? .orange : .secondary
    Text(mode == "approve" ? "Allowed" : mode == "ask" ? "Needs approval" : "Blocked")
      .font(.system(size: 12, weight: .medium)).foregroundStyle(ink)
      .padding(.vertical, 4).padding(.horizontal, 7).background(
        tint.opacity(0.12), in: RoundedRectangle(cornerRadius: 5))
  }
}
struct ManualSetup: View {
  @ObservedObject var m: Workspace
  var body: some View {
    let manual = m.library["manual"]
    let json = Record([
      "mcpServers": ["link": ["command": "mlink", "args": manual["args"].strings]]
    ]).pretty
    Heading("Any MCP client", "One Link entry works across your permitted services.")
    if manual["available"].flag {
      Text("Standard input and output · stdio").font(.headline)
      CodeBlock(text: json)
      Button("Copy stdio configuration") { m.copy(json) }.controlID("copy-stdio")
    }
    if let url = manual["url"].value as? String {
      Text("Streamable HTTP").font(.headline)
      Text(url).textSelection(.enabled).font(.body.monospaced())
      Button("Copy HTTP address") { m.copy(url) }.controlID("copy-http")
    }
    Text(
      "Use a scoped credential in the client’s secure settings. Keep tokens out of URLs. Restart the client and ask it to list Link’s tools."
    ).foregroundStyle(.secondary)
  }
}
struct MarkPicker: View {
  @ObservedObject var m: Workspace
  let address: String
  var body: some View {
    Heading("Choose an icon", "An icon affects appearance only. All recognition happens offline.")
    TextField("Find an icon", text: $m.iconQuery).textFieldStyle(.roundedBorder)
    HStack {
      Button("Automatic") { m.saveIcon("auto", address: address) }
      Button("Generic") { m.saveIcon("generic", address: address) }
    }
    LazyVGrid(columns: [GridItem(.adaptive(minimum: 114), spacing: 10)], spacing: 10) {
      ForEach(
        MarkBook.index["names"].fields.keys.sorted().filter { key in
          m.iconQuery.isEmpty
            || MarkBook.index["names"].text(key).localizedCaseInsensitiveContains(m.iconQuery)
        }, id: \.self
      ) { key in
        Button {
          m.saveIcon(key, address: address)
        } label: {
          VStack(spacing: 7) {
            ProductMark(id: key, size: 32)
            Text(MarkBook.index["names"].text(key)).lineLimit(1)
          }
          .frame(maxWidth: .infinity, minHeight: 80).contentShape(Rectangle())
          .background(panelFill, in: RoundedRectangle(cornerRadius: 10))
        }.buttonStyle(.plain).controlID("icon-" + key)
      }
    }.disabled(m.busy)
  }
}
struct PairWorkspace: View {
  @ObservedObject var m: Workspace
  @State private var showCA = false
  var body: some View {
    Heading("Add work access", "Personal connections and the default gateway stay unchanged.")
    VStack(alignment: .leading, spacing: 14) {
      TextField("Workspace name", text: $m.pairing.name)
      TextField("Trusted HTTPS gateway", text: $m.pairing.url)
      TextField("Device name", text: $m.pairing.device)
      Toggle("Use a private certificate authority for this gateway", isOn: $showCA)
        .toggleStyle(.checkbox).controlID("pair-ca")
        .onChange(of: showCA) { open in if !open { m.pairing.caFile = "" } }
      if showCA {
        VStack(alignment: .leading, spacing: 7) {
          TextField("Absolute path to the public PEM certificate", text: $m.pairing.caFile)
          Text(
            "Use a trusted public certificate from your operator. This trust applies only to the selected gateway."
          ).foregroundStyle(.secondary).font(.callout)
        }.padding(.vertical, 6)
      }
      SecureField("Single-use invitation", text: $m.pairing.code)
      Text(
        "Check the HTTPS address before accepting. This computer will get its own revocable device credential."
      ).foregroundStyle(.secondary)
    }.textFieldStyle(.roundedBorder).controlSize(.large).disabled(m.busy)
    Button("Accept invitation") {
      let input = m.pairing
      let payload = [
        "name": input.name, "url": input.url, "device": input.device,
        "caFile": showCA ? input.caFile : "", "invite": input.code,
      ]
      m.pairing.code = ""
      m.perform("pair", payload) { _ in
        m.go(.connections)
        m.status = "Workspace added. Choose it in the sidebar."
      }
    }.controlSize(.large).buttonStyle(.borderedProminent).controlID("accept-work").disabled(
      m.busy || m.paired || m.pairing.name.isEmpty || m.pairing.device.isEmpty
        || m.pairing.url.isEmpty || m.pairing.code.isEmpty)
  }
}
