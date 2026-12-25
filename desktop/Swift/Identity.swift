import AppKit
import CoreText
import SwiftUI

/// Fixed bundle assets only. App names, URLs and unverified client metadata
/// never supply an image, a file path or a network location.
enum MarkBook {
  static let index: Record = read("index")
  private static let marks = read("marks")
  private static let images: NSCache<NSString, NSImage> = {
    let cache = NSCache<NSString, NSImage>()
    cache.countLimit = 64
    return cache
  }()

  static func installFont() {
    if let url = Bundle.main.url(forResource: "Geist-Variable", withExtension: "ttf") {
      CTFontManagerRegisterFontsForURL(url as CFURL, .process, nil)
    }
  }
  private static func read(_ name: String) -> Record {
    guard let url = Bundle.main.url(forResource: name, withExtension: "json"),
      let bytes = try? Data(contentsOf: url, options: .mappedIfSafe),
      let value = try? JSONSerialization.jsonObject(with: bytes)
    else { return Record() }
    return Record(value)
  }
  static func load(_ id: String) -> NSImage? {
    guard index["names"][id].present else { return nil }
    if let image = images.object(forKey: id as NSString) { return image }
    guard let data = Data(base64Encoded: marks.text(id)), let image = NSImage(data: data) else {
      return nil
    }
    images.setObject(image, forKey: id as NSString)
    return image
  }
  static func client(_ id: String) -> String {
    switch id {
    case "claude-code": return "claudecode"
    case "claude-desktop": return "claude"
    case "gemini": return "geminicli"
    default: return id
    }
  }
  static func service(_ item: Record) -> String {
    if let icon = item["icon"].value as? String, icon != "auto" { return icon }
    let brand = item.text("brand")
    if index["names"][brand].present { return brand }
    // Saved stdio connections and older gateways often have no known host.
    // Only look up IDs from our bundle. These hints never identify an account.
    let slug = item.text("integration").lowercased()
    let components = slug.split(whereSeparator: { !$0.isLetter && !$0.isNumber })
    let stem = components.last == "mcp" ? components.dropLast() : components[...]
    let key = stem.joined()
    if !key.isEmpty, index["names"][key].present { return key }
    if let suffix = stem.last, ["remote", "eu", "us", "local"].contains(suffix) {
      let base = stem.dropLast().joined()
      if index["names"][base].present { return base }
    }
    let name = item.title.lowercased().split(whereSeparator: { !$0.isLetter && !$0.isNumber })
    let label = name.joined()
    if index["names"][label].present { return label }
    return "generic"
  }
  static func recognize(_ raw: String) -> String {
    guard let url = URLComponents(string: raw), url.scheme?.lowercased() == "https",
      url.user == nil, url.password == nil, url.port == nil || url.port == 443,
      var host = url.host?.lowercased()
    else { return "generic" }
    if host.hasSuffix(".") { host.removeLast() }
    if host.hasPrefix("www.") { host.removeFirst(4) }
    let path = url.percentEncodedPath.lowercased().split(separator: "/").prefix(2)
    for n in (0...path.count).reversed() {
      let key = ([host] + path.prefix(n).map(String.init)).joined(separator: "/")
      if let id = index["hosts"][key].value as? String { return id }
    }
    if host.hasSuffix(".slack.com") && host.split(separator: ".").count == 3 { return "slack" }
    return "generic"
  }
}

struct ProductMark: View {
  let id: String
  var size: CGFloat = 32
  var fallback = "server.rack"
  var name = ""
  var custom: NSImage?
  @Environment(\.colorScheme) private var scheme
  private var letters: String {
    let tokens = name.split(whereSeparator: { !$0.isLetter && !$0.isNumber })
    return String(tokens.prefix(2).compactMap(\.first)).uppercased()
  }
  private var ink: Color {
    let value = name.utf8.reduce(0) { ($0 * 31 + Int($1)) % 360 }
    return Color(
      hue: Double(value) / 360, saturation: scheme == .dark ? 0.42 : 0.76,
      brightness: scheme == .dark ? 0.98 : 0.49)
  }
  var body: some View {
    Group {
      if let picture = custom ?? MarkBook.load(id) {
        Image(nsImage: picture).resizable().interpolation(.high).scaledToFit()
          .padding(size * 0.14)
          .frame(width: size, height: size).background(.white)
      } else if !letters.isEmpty {
        Text(letters).font(.system(size: size * 0.39, weight: .semibold, design: .rounded))
          .lineLimit(1).minimumScaleFactor(0.7).foregroundStyle(ink)
          .frame(width: size, height: size).background(ink.opacity(0.15))
      } else {
        Image(systemName: fallback).font(.system(size: size * 0.46, weight: .medium))
          .foregroundStyle(.secondary).frame(width: size, height: size).background(
            .primary.opacity(0.05))
      }
    }.frame(width: size, height: size).clipShape(RoundedRectangle(cornerRadius: size * 0.26))
      .overlay(RoundedRectangle(cornerRadius: size * 0.26).strokeBorder(.primary.opacity(0.11)))
      .accessibilityHidden(true)
  }
}
extension Record {
  var mark: String {
    if self["integration"].present { return MarkBook.service(self) }
    return text("brand", "generic")
  }
  var accountName: String {
    text("providerAccount").trimmingCharacters(in: .whitespacesAndNewlines)
  }
  var signInLabel: String { accountName.isEmpty ? "Authentication" : "Runs as" }
  var providerIdentity: String {
    if !accountName.isEmpty { return accountName }
    if text("accountMode") == "individual" {
      return loginNeeded ? "Sign in required" : "Your provider account"
    }
    let auth = self["auth"]
    switch auth.text("state") {
    case "unavailable": return "No sign-in required"
    case "local": return "Local app"
    case "shared": return "Workspace connection"
    case "sign_in_required", "expired", "failed":
      return auth.text("method") == "oauth" ? "OAuth" : "Sign-in required"
    case "waiting_for_browser", "exchanging": return "Signing in…"
    case "refreshing": return "Refreshing…"
    case "connected":
      switch auth.text("method") {
      case "helper": return "Credential helper"
      case "oauth", "oauth2": return "OAuth"
      default: return "Saved credentials"
      }
    default: return "Not reported"
    }
  }
  var toolCountLabel: String {
    let n = self["toolCount"].number
    return "\(n) tool\(n == 1 ? "" : "s")"
  }
  var summaryLine: String {
    if needsAttention { return connectionState }
    if !accountName.isEmpty { return accountName + " · " + toolCountLabel }
    return toolCountLabel + (text("transport") == "stdio" ? " · Local" : "")
  }
  var loginNeeded: Bool {
    ["sign_in_required", "failed", "expired"].contains(self["auth"].text("state"))
  }
  var connectionState: String {
    if text("reviewState") == "quarantined" { return "Needs review" }
    if self["auth"]["pendingUntil"].present { return "Waiting for sign-in" }
    switch self["auth"].text("state") {
    case "expired": return "Sign-in expired"
    case "failed": return "Sign-in failed"
    case "sign_in_required": return "Sign-in required"
    case "exchanging", "waiting_for_browser": return "Signing in…"
    case "refreshing": return "Refreshing…"
    default: break
    }
    if self["toolCount"].number == 0 { return "No saved tools" }
    if availableCount == 0 { return "No tool access" }
    if status == "Connected" {
      return self["tools"].rows.contains(where: { $0["changed"].flag }) ? "Review changes" : "Ready"
    }
    return status
  }
  var availableCount: Int {
    self["tools"].rows.reduce(0) { $0 + ($1.text("policy") == "block" ? 0 : 1) }
  }
}

struct IdentityRow: View {
  let icon: String, title: String, detail: String
  var caption = ""
  var fallback = "server.rack"
  var custom: NSImage?
  let action: () -> Void
  var body: some View {
    Button(action: action) {
      HStack(spacing: 13) {
        ProductMark(
          id: icon, size: 34, fallback: fallback, name: icon == "generic" ? title : "",
          custom: custom)
        VStack(alignment: .leading, spacing: 3) {
          Text(title).font(.system(size: 14, weight: .semibold)).lineLimit(2)
          Text(detail).font(.callout).foregroundStyle(.secondary).lineLimit(3)
        }
        Spacer()
        if !caption.isEmpty { Text(caption).font(.callout).foregroundStyle(.secondary) }
        Image(systemName: "chevron.right").font(.caption.bold()).foregroundStyle(.tertiary)
      }.padding(14).contentShape(Rectangle())
    }.buttonStyle(.plain)
  }
}
