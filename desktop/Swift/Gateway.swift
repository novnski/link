import Darwin
import Foundation

/// Read-only JSON from the bundled Link CLI. Secrets stay in the CLI vault.
/// The CLI limits each response to its selected workspace and capabilities.
struct Record: Identifiable {
  let value: Any
  init(_ value: Any? = nil) { self.value = value ?? NSNull() }
  var fields: [String: Any] { value as? [String: Any] ?? [:] }
  subscript(_ key: String) -> Record { Record((value as? [String: Any])?[key]) }
  func text(_ key: String, _ fallback: String = "") -> String {
    (value as? [String: Any])?[key] as? String ?? fallback
  }
  var string: String { value as? String ?? "" }
  var flag: Bool { value as? Bool ?? false }
  var present: Bool { !(value is NSNull) }
  var number: Int { (value as? NSNumber)?.intValue ?? 0 }
  var rows: [Record] { (value as? [Any] ?? []).map { Record($0) } }
  var strings: [String] { value as? [String] ?? [] }
  var id: String {
    for key in ["requestId", "address", "path", "key", "id", "slug", "name", "client"] {
      if let v = (value as? [String: Any])?[key] as? String { return v }
    }
    return string
  }
  var pretty: String {
    if let s = value as? String { return s }
    guard
      let data = try? JSONSerialization.data(
        withJSONObject: value,
        options: [.prettyPrinted, .sortedKeys, .fragmentsAllowed, .withoutEscapingSlashes])
    else { return "" }
    return String(decoding: data, as: UTF8.self)
  }
  var requirementKey: String { text("scope") + "/" + text("name") }
  var title: String {
    let name = text("label", text("name", text("path", text("slug"))))
    // The gateway appends the process scope for text clients. The desktop
    // exposes it separately alongside transport and profile.
    let scope = text("scope")
    let suffix = " · " + scope
    if !scope.isEmpty, self["integration"].present, name.hasSuffix(suffix) {
      return String(name.dropLast(suffix.count))
    }
    return name
  }
  var needsAttention: Bool {
    ["expired", "failed", "sign_in_required", "waiting_for_browser", "exchanging", "refreshing"]
      .contains(
        self["auth"].text("state"))
      || text("reviewState") == "quarantined" || availableCount == 0
      || self["tools"].rows.contains { $0["changed"].flag }
  }
  var status: String {
    if text("reviewState") == "quarantined" { return "Quarantined" }
    if self["auth"]["pendingUntil"].present { return "Waiting for sign-in" }
    if ["expired", "failed", "sign_in_required"].contains(self["auth"].text("state")) {
      return "Sign in again"
    }
    if availableCount == 0 { return "No tools" }
    return "Connected"
  }
}

struct GatewayError: LocalizedError {
  let message: String
  let transient: Bool
  init(_ message: String, transient: Bool = false) {
    self.message = message
    self.transient = transient
  }
  var errorDescription: String? { message }
}

struct Gateway {
  private let executable: URL
  private let profile: URL
  let target: String
  static var dataDirectory: String {
    ProcessInfo.processInfo.environment["LINK_DATA_DIR"]
      ?? FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".link").path
  }

  init(target: String) throws {
    let env = ProcessInfo.processInfo.environment
    let helper = Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/mlink")
    if FileManager.default.isExecutableFile(atPath: helper.path) {
      executable = helper
    } else if let path = env["LINK_DESKTOP_CLI"], path.hasPrefix("/"),
      FileManager.default.isExecutableFile(atPath: path)
    {
      executable = URL(fileURLWithPath: path)
    } else {
      throw GatewayError("Install the matching Link.app package with its CLI.")
    }
    let root = Self.dataDirectory
    guard root.hasPrefix("/"), !target.isEmpty, !target.hasPrefix("-") else {
      throw GatewayError("Invalid gateway selection.")
    }
    profile = URL(fileURLWithPath: root, isDirectory: true)
    self.target = target
  }

  @MainActor
  func send(_ operation: String, _ body: [String: Any] = [:]) async throws -> Record {
    let input = try JSONSerialization.data(withJSONObject: ["operation": operation, "body": body])
    guard input.count <= 65536 else {
      throw GatewayError("Request exceeds 64 KiB. Reduce the input before sending.")
    }
    let helper = GatewayHelper()
    let url = executable
    let folder = profile
    let workspace = target
    let data: Data = try await withTaskCancellationHandler {
      try Task.checkCancellation()
      return try await withCheckedThrowingContinuation { continuation in
        DispatchQueue.global(qos: .userInitiated).async {
          let result = Result {
            try helper.exchange(input, url: url, folder: folder, workspace: workspace)
          }
          continuation.resume(with: result)
        }
      }
    } onCancel: {
      helper.stop()
    }
    try Task.checkCancellation()
    let reply = Record(try JSONSerialization.jsonObject(with: data))
    guard reply["ok"].flag else {
      throw GatewayError(
        reply.text("message", "The gateway declined this request.").replacingOccurrences(
          of: "_", with: " "), transient: reply["transient"].flag)
    }
    return reply["data"]
  }
}

// Launch and cancellation can race. Serialize them so cancelling a queued
// request also prevents it from starting. Blocking pipe I/O stays off MainActor.
private final class GatewayHelper: @unchecked Sendable {
  private let lock = NSLock()
  private let proc = Process()
  private var stopped = false

  private func start() throws {
    lock.lock()
    defer { lock.unlock() }
    guard !stopped else { throw CancellationError() }
    try proc.run()
  }

  func stop() {
    lock.lock()
    defer { lock.unlock() }
    stopped = true
    if proc.isRunning {
      // This is the disposable desktop request helper, never the service.
      kill(proc.processIdentifier, SIGKILL)
    }
  }

  func exchange(_ input: Data, url: URL, folder: URL, workspace: String) throws -> Data {
    // Leave room for the gateway's 320-second request deadline.
    let deadline = DispatchWorkItem { [weak self] in self?.stop() }
    DispatchQueue.global().asyncAfter(deadline: .now() + 330, execute: deadline)
    defer { deadline.cancel() }
    proc.executableURL = url
    proc.arguments = ["--data-dir", folder.path, "--remote", workspace, "desktop", "--request"]
    var env = ProcessInfo.processInfo.environment
    if env.removeValue(forKey: "LINK_MALLOC_BOOTSTRAPPED") != nil {
      env["MallocSpaceEfficient"] = nil
    }
    for k in [
      "LINK_SERVER", "LINK_SERVER_TOKEN", "LINK_GATEWAY_TOKEN", "LINK_GATEWAY_TOKEN_FILE",
      "LINK_ENCRYPTION_KEY", "LINK_ENCRYPTION_KEY_FILE", "EXECUTOR_ENCRYPTION_KEY",
      "LINK_DESKTOP_REMOTE", "LINK_DESKTOP_CLI",
    ] { env[k] = nil }
    proc.environment = env
    let sink = Pipe()
    let output = Pipe()
    proc.standardInput = sink
    proc.standardOutput = output
    proc.standardError = FileHandle.nullDevice
    try start()
    defer {
      if proc.isRunning {
        stop()
        proc.waitUntilExit()
      }
    }
    try sink.fileHandleForWriting.write(contentsOf: input)
    try sink.fileHandleForWriting.close()
    var bytes = Data()
    while let chunk = try output.fileHandleForReading.read(upToCount: 65_536), !chunk.isEmpty {
      guard bytes.count + chunk.count <= 8 * 1024 * 1024 else {
        throw GatewayError("The response is too large for the desktop.")
      }
      bytes.append(chunk)
    }
    proc.waitUntilExit()
    guard proc.terminationStatus == 0 else {
      throw GatewayError("Could not reach the selected gateway. Check the service or pairing.")
    }
    return bytes
  }
}

enum Access: String, CaseIterable, Identifiable {
  case approve, ask, block, inherit
  var id: String { rawValue }
  var name: String {
    switch self {
    case .approve: return "Always allow"
    case .ask: return "Ask every time"
    case .block: return "Block"
    case .inherit: return "Inherit"
    }
  }
  init(_ raw: Record) { self = Self(rawValue: raw.string) ?? .inherit }
}
struct RuleEdit: Identifiable {
  let target: Record
  var choice: Access
  var id: String { target.id }
  init(_ target: Record) {
    self.target = target
    choice = Access(target["override"])
  }
}
struct DecisionPrompt: Identifiable {
  let id = UUID()
  let title: String
  let body: String
  let button: String
  let destructive: Bool
  let apply: @MainActor () -> Void
  init(
    _ title: String, _ body: String, _ button: String, destructive: Bool = false,
    apply: @escaping @MainActor () -> Void
  ) {
    self.title = title
    self.body = body
    self.button = button
    self.destructive = destructive
    self.apply = apply
  }
}
