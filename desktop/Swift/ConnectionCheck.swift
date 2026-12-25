import SwiftUI

struct ConnectionCheck {
  let address: String
  let generation: Int
  var result: Record?
  var failure: String?
  var running: Bool { result == nil && failure == nil }
}

extension Workspace {
  func testConnection(_ service: Record) {
    guard online, !busy, !service.loginNeeded, service.text("reviewState") != "quarantined",
      connectionCheck?.running != true
    else { return }
    let address = service.id
    error = ""
    status = ""
    var body: [String: Any] = ["action": "probe", "address": address]
    if service["generation"].present { body["generation"] = service["generation"].value }
    connectionCheck = ConnectionCheck(address: address, generation: service["generation"].number)
    read(
      "library", body,
      onFailure: { [weak self] message in
        guard self?.connectionCheck?.address == address else { return }
        self?.connectionCheck?.failure = message
      },
      done: { [weak self] data in
        guard let self, connectionCheck?.address == address else { return }
        guard data.text("address") == address else {
          connectionCheck?.failure = "The connection changed. Try again."
          return
        }
        connectionCheck?.result = data
        record("Connection tested", service.title + " · " + data.toolCountLabel)
      })
  }
}

struct TestConnectionButton: View {
  @ObservedObject var m: Workspace
  let service: Record
  var identifier = "test-connection"
  var body: some View {
    let running = m.connectionCheck?.address == service.id && m.connectionCheck?.running == true
    Button {
      m.testConnection(service)
    } label: {
      HStack(spacing: 6) {
        if running {
          ProgressView().controlSize(.small)
        } else {
          Image(systemName: "bolt.horizontal")
        }
        Text(running ? "Testing…" : "Test connection")
      }.frame(minWidth: 123)
    }
    .disabled(
      m.busy || m.connectionCheck?.running == true || service.loginNeeded
        || service["auth"]["pendingUntil"].present || service.text("reviewState") == "quarantined"
    )
    .help("Check the provider’s tool list without running a tool")
    .controlID(identifier)
  }
}

struct ConnectionResult: View {
  @ObservedObject var m: Workspace
  let service: Record
  var body: some View {
    if let check = m.connectionCheck, check.address == service.id, !check.running {
      let passed = check.result != nil
      let color: Color = passed ? .green : .orange
      VStack(alignment: .leading, spacing: 10) {
        HStack(alignment: .top, spacing: 9) {
          Image(systemName: passed ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
            .foregroundStyle(color)
          VStack(alignment: .leading, spacing: 4) {
            if let data = check.result {
              Text("Connection verified").font(.headline)
              Text(
                data["firstDiscovery"].flag
                  ? "Found \(data.toolCountLabel). Refresh tools to save this preview."
                  : "\(data.toolCountLabel) available. No tools were run."
              )
              .foregroundStyle(.secondary)
            } else {
              Text("Connection check failed").font(.headline)
              Text(check.failure ?? "").foregroundStyle(.secondary).textSelection(.enabled)
            }
          }.fixedSize(horizontal: false, vertical: true)
          Spacer(minLength: 4)
          Button {
            m.connectionCheck = nil
          } label: {
            Image(systemName: "xmark").frame(width: 20, height: 20)
          }.buttonStyle(.plain).accessibilityLabel("Dismiss test result").controlID("dismiss-check")
        }
      }.font(.callout).padding(12).frame(maxWidth: .infinity, alignment: .leading)
        .background(color.opacity(0.09), in: RoundedRectangle(cornerRadius: 9))
        .controlID(passed ? "connection-test-passed" : "connection-test-failed")
    }
  }
}

struct UncachedTools: View {
  @ObservedObject var m: Workspace
  let service: Record
  @State private var filter = ""
  var body: some View {
    if let check = m.connectionCheck, check.address == service.id, let data = check.result,
      data["firstDiscovery"].flag
    {
      let tools = data["tools"].rows
      let filtered = tools.filter { matchesTerms(filter, [$0.id, titleForTool($0.text("name"))]) }
      VStack(alignment: .leading, spacing: 10) {
        PaneHeader(title: "Tool preview", caption: "Not saved")
        if tools.count > 5 { ListSearch(prompt: "Search preview", text: $filter) }
        if filtered.isEmpty { Text("No matching tools").foregroundStyle(.secondary) }
        LazyVStack(spacing: 0) {
          ForEach(filtered) { tool in
            HStack {
              Text(m.labelForTool(tool.text("name")))
              Spacer()
              PolicyPill(mode: tool.text("policy"))
            }.frame(minHeight: 38)
            if tool.id != filtered.last?.id { Divider() }
          }
        }
      }
    } else if !service.loginNeeded {
      Text(
        m.paired ? "No tools are available to this profile." : "Refresh tools to load the catalog."
      )
      .foregroundStyle(.secondary).font(.callout)
    }
  }
}
