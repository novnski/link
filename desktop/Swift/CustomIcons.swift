import AppKit
import CryptoKit
import ImageIO
import SwiftUI
import UniformTypeIdentifiers

struct IconDraft {
  var url = ""
  var loading = false
  var preview: Data?
  var error = ""
}

/// Customer artwork is an explicit preference on this Mac. Only the normalized
/// pixels are stored. Neither the original URL nor a source file is reopened.
enum IconStore {
  private static var folder: URL {
    URL(fileURLWithPath: Gateway.dataDirectory, isDirectory: true)
      .appendingPathComponent("desktop-icons", isDirectory: true)
  }
  private static func file(_ address: String) -> URL {
    let key = SHA256.hash(data: Data(address.utf8)).map { String(format: "%02x", $0) }.joined()
    return folder.appendingPathComponent(key + ".png")
  }
  static func load(_ services: [Record]) -> [String: NSImage] {
    guard let names = try? FileManager.default.contentsOfDirectory(atPath: folder.path),
      !names.isEmpty
    else { return [:] }
    let known = Set(names)
    var result: [String: NSImage] = [:]
    for service in services where service["capabilities"]["access"].flag {
      let url = file(service.id)
      if known.contains(url.lastPathComponent) { result[service.id] = NSImage(contentsOf: url) }
    }
    return result
  }
  static func save(_ bytes: Data?, address: String) throws {
    let url = file(address)
    if let bytes {
      try FileManager.default.createDirectory(
        at: folder, withIntermediateDirectories: true,
        attributes: [.posixPermissions: 0o700])
      try bytes.write(to: url, options: .atomic)
    } else if FileManager.default.fileExists(atPath: url.path) {
      try FileManager.default.removeItem(at: url)
    }
  }
}

enum IconImport {
  private static let limit = 5 * 1024 * 1024
  private static let tooLarge = GatewayError("Choose an image smaller than 5 MB.")
  private static let invalid = GatewayError(
    "Choose an image such as a PNG, JPEG, WebP or ICO file.")
  private static let missing = GatewayError(
    "No icon found. Try a direct image link or choose a file.")

  private static func normalize(_ data: Data) async throws -> Data {
    guard !data.isEmpty else { throw invalid }
    guard data.count <= limit else { throw tooLarge }
    guard let source = CGImageSourceCreateWithData(data as CFData, nil),
      CGImageSourceGetCount(source) > 0
    else { return try await svg(data) }
    let options: [CFString: Any] = [
      kCGImageSourceCreateThumbnailFromImageAlways: true,
      kCGImageSourceCreateThumbnailWithTransform: true,
      kCGImageSourceThumbnailMaxPixelSize: 96,
      kCGImageSourceShouldCacheImmediately: true,
    ]
    // ICO containers can start with a 16 pt representation. Prefer the
    // sharpest frame without decoding the other sizes or animation frames.
    var index = 0
    if CGImageSourceGetType(source) as String? == UTType.ico.identifier {
      var largest = 0
      for i in 0..<min(CGImageSourceGetCount(source), 64) {
        if let properties = CGImageSourceCopyPropertiesAtIndex(source, i, nil) as? [CFString: Any],
          let width = properties[kCGImagePropertyPixelWidth] as? Int, width > largest
        {
          index = i
          largest = width
        }
      }
    }
    guard let image = CGImageSourceCreateThumbnailAtIndex(source, index, options as CFDictionary),
      image.width <= 96, image.height <= 96
    else { throw invalid }
    // Render a new bitmap to strip source metadata, embedded thumbnails and animation.
    guard
      let canvas = CGContext(
        data: nil, width: image.width, height: image.height,
        bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
    else { throw invalid }
    canvas.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
    guard let pixels = canvas.makeImage(),
      let png = NSBitmapImageRep(cgImage: pixels).representation(using: .png, properties: [:])
    else { throw invalid }
    return png
  }

  // AppKit can rasterize standalone SVG favicons that ImageIO cannot read.
  // Never embed a web view or retain the original markup.
  @MainActor private static func svg(_ data: Data) throws -> Data {
    guard let xml = String(data: data, encoding: .utf8),
      xml.range(of: #"<svg[\s>]"#, options: [.regularExpression, .caseInsensitive]) != nil,
      xml.range(
        of: #"<(script|image|foreignObject|!ENTITY)|@import|href\s*=\s*["'](?!#)|url\(\s*(?!#)"#,
        options: [.regularExpression, .caseInsensitive]) == nil,
      let image = NSImage(data: data), image.size.width.isFinite, image.size.height.isFinite,
      image.size.width > 0, image.size.height > 0
    else { throw invalid }
    let longer = max(image.size.width, image.size.height)
    let width = max(1, Int((image.size.width / longer * 96).rounded()))
    let height = max(1, Int((image.size.height / longer * 96).rounded()))
    guard
      let bitmap = NSBitmapImageRep(
        bitmapDataPlanes: nil, pixelsWide: width, pixelsHigh: height, bitsPerSample: 8,
        samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
        bytesPerRow: 0, bitsPerPixel: 0), let context = NSGraphicsContext(bitmapImageRep: bitmap)
    else { throw invalid }
    NSGraphicsContext.saveGraphicsState()
    defer { NSGraphicsContext.restoreGraphicsState() }
    NSGraphicsContext.current = context
    image.draw(
      in: NSRect(x: 0, y: 0, width: width, height: height), from: .zero, operation: .copy,
      fraction: 1)
    context.flushGraphics()
    guard let png = bitmap.representation(using: .png, properties: [:]) else { throw invalid }
    return png
  }

  static func local(_ url: URL) async throws -> Data {
    guard url.isFileURL else { throw invalid }
    let scoped = url.startAccessingSecurityScopedResource()
    defer { if scoped { url.stopAccessingSecurityScopedResource() } }
    let info = try url.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey])
    guard info.isRegularFile == true else { throw invalid }
    guard (info.fileSize ?? 0) <= limit else { throw tooLarge }
    return try await normalize(Data(contentsOf: url, options: .mappedIfSafe))
  }

  private static func allowed(_ url: URL) -> Bool {
    guard let host = url.host, !host.isEmpty, url.user == nil, url.password == nil else {
      return false
    }
    return url.scheme == "https"
      || (url.scheme == "http" && ["localhost", "127.0.0.1", "[::1]"].contains(host))
  }

  private final class Redirects: NSObject, URLSessionTaskDelegate {
    func urlSession(
      _ session: URLSession, task: URLSessionTask,
      willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest,
      completionHandler: @escaping (URLRequest?) -> Void
    ) {
      completionHandler(request.url.map(IconImport.allowed) == true ? request : nil)
    }
  }

  private static func fetch(_ url: URL, using session: URLSession) async throws -> (Data, URL, Bool)
  {
    guard allowed(url) else { throw missing }
    let (bytes, response) = try await session.bytes(from: url)
    defer { bytes.task.cancel() }
    guard let http = response as? HTTPURLResponse, (200...299).contains(http.statusCode),
      let final = response.url, allowed(final)
    else { throw missing }
    let page = response.mimeType == "text/html" || response.mimeType == "application/xhtml+xml"
    guard page || response.expectedContentLength <= limit else { throw tooLarge }
    var data = Data()
    for try await byte in bytes {
      if page && data.count == 256 * 1024 { break }
      guard data.count < limit else { throw tooLarge }
      data.append(byte)
    }
    return (data, final, page)
  }

  // Read icon hints in the head only. Do not render the page or load its scripts.
  private static func candidates(_ data: Data, page: URL) -> [URL] {
    let html = String(decoding: data, as: UTF8.self)
    let head = String(
      html[..<(html.range(of: "</head", options: .caseInsensitive)?.lowerBound ?? html.endIndex)])
    var urls: [URL] = []
    if let tags = try? NSRegularExpression(
      pattern: #"<link\b[^>]{1,4096}>"#, options: .caseInsensitive),
      let attr = try? NSRegularExpression(
        pattern: #"\s(rel|href)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#, options: .caseInsensitive
      )
    {
      for match in tags.matches(in: head, range: NSRange(head.startIndex..., in: head)) {
        var fields: [String: String] = [:]
        for field in attr.matches(in: head, range: match.range) {
          guard let key = Range(field.range(at: 1), in: head),
            let value = (2...4).compactMap({ Range(field.range(at: $0), in: head) }).first
          else { continue }
          fields[head[key].lowercased()] = String(head[value])
        }
        guard let rel = fields["rel"]?.lowercased().split(whereSeparator: \.isWhitespace),
          rel.contains("icon") || rel.contains("apple-touch-icon"),
          let href = fields["href"]?.replacingOccurrences(of: "&amp;", with: "&"),
          let icon = URL(string: href, relativeTo: page)?.absoluteURL, allowed(icon),
          !urls.contains(icon)
        else { continue }
        if rel.contains("apple-touch-icon") { urls.insert(icon, at: 0) } else { urls.append(icon) }
        if urls.count == 4 { break }
      }
    }
    if let fallback = URL(string: "/favicon.ico", relativeTo: page)?.absoluteURL,
      !urls.contains(fallback)
    {
      urls.append(fallback)
    }
    return urls
  }

  static func web(_ text: String) async throws -> Data {
    let input = text.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !input.isEmpty, let url = URL(string: input.contains("://") ? input : "https://" + input),
      allowed(url)
    else { throw GatewayError("Enter an HTTPS link without a username or password.") }
    let config = URLSessionConfiguration.ephemeral
    config.httpCookieStorage = nil
    config.httpShouldSetCookies = false
    config.urlCredentialStorage = nil
    config.urlCache = nil
    config.timeoutIntervalForRequest = 8
    config.timeoutIntervalForResource = 12
    let session = URLSession(configuration: config, delegate: Redirects(), delegateQueue: nil)
    defer { session.invalidateAndCancel() }
    // An MCP endpoint can be a long-lived stream. Request its public website
    // instead, leaving the provider path and any query parameters behind.
    let isEndpoint =
      url.pathComponents.contains { ["mcp", "sse"].contains($0.lowercased()) }
      && url.pathExtension.isEmpty
    let source = isEndpoint ? (URL(string: "/", relativeTo: url)?.absoluteURL ?? url) : url
    let response: (Data, URL, Bool)
    do { response = try await fetch(source, using: session) } catch {
      guard isEndpoint, !Task.isCancelled else { throw error }
      response = (Data(), source, true)
    }
    let (data, final, page) = response
    if !page && !isEndpoint { return try await normalize(data) }
    for icon in candidates(data, page: final) {
      try Task.checkCancellation()
      if let (bytes, _, isPage) = try? await fetch(icon, using: session), !isPage,
        let pixels = try? await normalize(bytes)
      {
        return pixels
      }
    }
    throw missing
  }
}

extension Workspace {
  func clearIconDraft() {
    iconTask?.cancel()
    iconTask = nil
    iconDraft = IconDraft()
  }
  func importIcon(file: URL? = nil) {
    guard case .panel(.icon(let id)) = route, !paired else { return }
    let text = iconDraft.url
    iconTask?.cancel()
    iconDraft = IconDraft(url: file == nil ? text : "", loading: true)
    iconTask = Task { [weak self] in
      defer { if !Task.isCancelled { self?.iconDraft.loading = false } }
      do {
        let data: Data
        if let file {
          data = try await IconImport.local(file)
        } else {
          data = try await IconImport.web(text)
        }
        guard !Task.isCancelled, self?.route == .panel(.icon(id)) else { return }
        self?.iconDraft.preview = data
      } catch {
        guard !Task.isCancelled else { return }
        self?.iconDraft.error =
          (error as? GatewayError)?.message ?? "Couldn’t open the image. Check the file or link."
      }
    }
  }
  func applyIcon(address: String) {
    guard !paired, route == .panel(.icon(address)), let png = iconDraft.preview,
      service(address)?["capabilities"]["access"].flag == true
    else { return }
    do {
      try IconStore.save(png, address: address)
      customIcons[address] = NSImage(data: png)
      back()
      status = "Icon saved on this Mac"
    } catch { iconDraft.error = "Couldn’t save the icon on this Mac." }
  }
}

struct MarkPicker: View {
  @ObservedObject var m: Workspace
  let address: String
  @State private var choosing = false
  private var url: Binding<String> {
    Binding(
      get: { m.iconDraft.url },
      set: { value in
        m.clearIconDraft()
        m.iconDraft.url = value
      })
  }
  private var keys: [String] {
    MarkBook.index["names"].fields.keys.filter { key in
      matchesTerms(m.iconQuery, [key, MarkBook.index["names"].text(key)])
    }.sorted { MarkBook.index["names"].text($0) < MarkBook.index["names"].text($1) }
  }
  var body: some View {
    if let service = m.service(address), !m.paired, service["capabilities"]["access"].flag {
      HStack(spacing: 14) {
        ProductMark(id: service.mark, size: 46, name: service.title, custom: m.customIcons[address])
        Heading("Connection icon", service.title)
      }
      VStack(alignment: .leading, spacing: 10) {
        HStack {
          Text("Custom image").font(.headline)
          Spacer()
          Button {
            choosing = true
          } label: {
            Label("Choose file…", systemImage: "folder")
          }
          .buttonStyle(QuietAction()).controlID("choose-icon-file")
        }
        HStack(spacing: 8) {
          TextField("Image, website or MCP URL", text: url)
            .textFieldStyle(.roundedBorder).controlSize(.large)
            .onSubmit { if !m.iconDraft.url.isEmpty { m.importIcon() } }
          Button("Preview") { m.importIcon() }
            .buttonStyle(QuietAction()).disabled(m.iconDraft.loading || m.iconDraft.url.isEmpty)
            .controlID("preview-url")
        }
        if !service.text("host").isEmpty && m.iconDraft.url.isEmpty {
          Button("Find the icon at " + service.text("host")) {
            url.wrappedValue = "https://" + service.text("host") + "/"
            m.importIcon()
          }.buttonStyle(.link)
        }
        if m.iconDraft.loading {
          HStack {
            ProgressView().controlSize(.small)
            Text("Preparing preview…")
            Button("Cancel") { m.clearIconDraft() }.buttonStyle(.link)
          }
        } else if let bytes = m.iconDraft.preview, let image = NSImage(data: bytes) {
          HStack(spacing: 12) {
            ProductMark(id: "", size: 40, custom: image)
            Text(
              "Optimized PNG · "
                + ByteCountFormatter.string(fromByteCount: Int64(bytes.count), countStyle: .file)
            )
            .font(.callout).foregroundStyle(.secondary)
            Spacer()
            Button("Apply icon") { m.applyIcon(address: address) }.buttonStyle(.borderedProminent)
              .controlID("apply-icon")
          }
        }
        if !m.iconDraft.error.isEmpty {
          Label(m.iconDraft.error, systemImage: "exclamationmark.triangle")
            .foregroundStyle(.orange).controlID("icon-error")
        }
        Text(
          "Preview finds a site icon or loads an image. Link saves only the optimized PNG on this Mac."
        )
        .foregroundStyle(.secondary).font(.callout).fixedSize(horizontal: false, vertical: true)
      }.fileImporter(isPresented: $choosing, allowedContentTypes: [.image]) { result in
        switch result {
        case .success(let file): m.importIcon(file: file)
        case .failure: m.iconDraft.error = "Couldn’t read this file. Choose another image."
        }
      }
      Divider()
      VStack(alignment: .leading, spacing: 12) {
        HStack {
          Text("Built-in icons").font(.headline)
          Spacer()
          Button("Automatic") { m.saveIcon("auto", address: address) }.controlID("icon-auto")
          Button("Initials") { m.saveIcon("generic", address: address) }.controlID("icon-initials")
        }.buttonStyle(QuietAction())
        ListSearch(prompt: "Find an icon", text: $m.iconQuery)
        let icons = keys
        if icons.isEmpty { Text("No matching icons").foregroundStyle(.secondary) }
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 102), spacing: 10)], spacing: 10) {
          ForEach(icons, id: \.self) { key in
            let name = MarkBook.index["names"].text(key)
            Button {
              m.saveIcon(key, address: address)
            } label: {
              VStack(spacing: 7) {
                ProductMark(id: key, size: 32)
                Text(name).lineLimit(1).font(.callout)
              }
              .frame(maxWidth: .infinity, minHeight: 76).contentShape(Rectangle())
              .background(.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 9))
              .overlay(
                RoundedRectangle(cornerRadius: 9).strokeBorder(
                  service.mark == key && m.customIcons[address] == nil
                    ? Color.accentColor : Color.clear))
            }.buttonStyle(.plain).help(name).controlID("icon-" + key)
          }
        }
      }.disabled(m.busy)
    } else {
      Text("This connection is no longer available.")
    }
  }
}
