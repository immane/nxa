import AppKit
import ImageIO
import Security
import UniformTypeIdentifiers
import WebKit

@MainActor
private func makeAlert(_ title: String, _ detail: String) -> NSAlert {
    let alert = NSAlert()
    alert.messageText = title
    alert.informativeText = detail
    return alert
}

private final class TitlebarDragView: NSView {
    override func mouseDown(with event: NSEvent) {
        window?.performDrag(with: event)
    }
}

private final class WorkspaceWebView: WKWebView {
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool {
        // Let one click activate the window and reach the WebKit control.
        if event?.type == .leftMouseDown { return true }
        return super.acceptsFirstMouse(for: event)
    }
}

private final class WorkspaceWindow: NSWindow {
    private var mouseDownForDrag: NSEvent?

    override func sendEvent(_ event: NSEvent) {
        switch event.type {
        case .leftMouseDown: mouseDownForDrag = event
        case .leftMouseUp: mouseDownForDrag = nil
        default: break
        }
        super.sendEvent(event)
    }

    func beginTitlebarDrag() {
        guard !styleMask.contains(.fullScreen), NSEvent.pressedMouseButtons & 1 != 0,
              let event = mouseDownForDrag,
              ProcessInfo.processInfo.systemUptime - event.timestamp < 0.5 else { return }
        mouseDownForDrag = nil
        performDrag(with: event)
    }
}

@MainActor
private final class TitlebarDragHandler: NSObject, WKScriptMessageHandler {
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard message.frameInfo.isMainFrame,
              let window = message.webView?.window as? WorkspaceWindow else { return }
        window.beginTitlebarDrag()
    }
}

@MainActor
private final class ImageMenuHandler: NSObject, WKScriptMessageHandler, WKDownloadDelegate {
    static let script = """
        document.addEventListener('contextmenu', event => {
            if (!event.isTrusted || !(event.target instanceof Element)) return;
            const image = event.target.closest('img, canvas.md-image');
            if (!image) return;
            let source;
            if (image instanceof HTMLCanvasElement) {
                try { source = image.toDataURL('image/png'); } catch { return; }
            } else {
                if (!image.complete || !image.naturalWidth) return;
                source = image.currentSrc || image.src;
            }
            if (!source || source.length > 24 * 1024 * 1024) return;
            const url = new URL(source, location.href);
            if (!(url.protocol === 'https:' || url.origin === location.origin ||
                  url.href.startsWith('data:image/'))) return;
            event.preventDefault();
            window.webkit.messageHandlers.imageMenu.postMessage(source);
        }, true);
        """

    private struct ImageDownload {
        let directory: URL
        let save: Bool
        var name: String
        var progress: NSKeyValueObservation?
    }

    nonisolated private static let maxBytes = 16 * 1024 * 1024
    private let origin: URL
    private var downloads: [ObjectIdentifier: ImageDownload] = [:]

    init(origin: URL) { self.origin = origin }

    private func isLocal(_ url: URL) -> Bool {
        url.scheme == origin.scheme && url.host == origin.host && url.port == origin.port
    }

    private func isImageURL(_ url: URL) -> Bool {
        guard url.user == nil, url.password == nil else { return false }
        switch url.scheme {
        case "https": return url.host != nil
        case "http": return isLocal(url)
        case "blob": return url.absoluteString.hasPrefix("blob:\(origin.absoluteString)/")
        case "data": return url.absoluteString.hasPrefix("data:image/")
        default: return false
        }
    }

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard message.frameInfo.isMainFrame, let frameURL = message.frameInfo.request.url,
              isLocal(frameURL), let view = message.webView, let window = view.window, window.isVisible,
              let source = message.body as? String, source.utf8.count <= 24 * 1024 * 1024,
              let url = URL(string: source), isImageURL(url) else { return }
        let menu = NSMenu()
        menu.addItem(menuItem("Open Image", #selector(openImage(_:)), view, url))
        menu.addItem(menuItem("Download Image…", #selector(saveImage(_:)), view, url))
        let point = view.convert(window.convertPoint(fromScreen: NSEvent.mouseLocation), from: nil)
        menu.popUp(positioning: nil, at: point, in: view)
    }

    private func menuItem(_ title: String, _ action: Selector, _ view: WKWebView, _ url: URL) -> NSMenuItem {
        let item = NSMenuItem(title: title, action: action, keyEquivalent: "")
        item.target = self
        item.representedObject = (view, url)
        return item
    }

    @objc private func openImage(_ sender: NSMenuItem) { start(sender, save: false) }
    @objc private func saveImage(_ sender: NSMenuItem) { start(sender, save: true) }

    private func start(_ sender: NSMenuItem, save: Bool) {
        guard let (view, url) = sender.representedObject as? (WKWebView, URL) else { return }
        view.startDownload(using: URLRequest(url: url)) { download in
            let directory = FileManager.default.temporaryDirectory
                .appendingPathComponent("nxa-image-\(UUID().uuidString)", isDirectory: true)
            do {
                try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false,
                                                        attributes: [.posixPermissions: 0o700])
                let id = ObjectIdentifier(download)
                let progress = download.progress.observe(\.completedUnitCount) { [weak self, weak download] progress, _ in
                    guard progress.completedUnitCount > Self.maxBytes else { return }
                    Task { @MainActor in
                        guard let self, let download, self.downloads[id] != nil else { return }
                        self.downloads[id]?.progress?.invalidate()
                        let _ = await download.cancel()
                        guard self.downloads[id] != nil else { return }
                        self.discard(id, in: download.webView?.window)
                    }
                }
                self.downloads[id] = ImageDownload(directory: directory, save: save, name: "Image", progress: progress)
                download.delegate = self
            } catch {
                download.cancel(nil)
                self.showError(in: view.window)
            }
        }
    }

    func download(_ download: WKDownload, decideDestinationUsing response: URLResponse,
                  suggestedFilename: String) async -> URL? {
        let id = ObjectIdentifier(download)
        guard var entry = downloads[id] else { return nil }
        guard let url = response.url, isImageURL(url), response.expectedContentLength <= Self.maxBytes,
              (response as? HTTPURLResponse).map({ (200...299).contains($0.statusCode) }) ?? true else {
            discard(id, in: download.webView?.window)
            return nil
        }
        let leaf = (suggestedFilename as NSString).lastPathComponent
        if url.scheme == "http" || url.scheme == "https" {
            entry.name = String(leaf.filter { $0.isASCII && ($0.isLetter || $0.isNumber || " ._-".contains($0)) }.prefix(160))
        }
        downloads[id] = entry
        return entry.directory.appendingPathComponent("image")
    }

    func download(_ download: WKDownload, decidedPolicyForHTTPRedirection response: HTTPURLResponse,
                  newRequest request: URLRequest) async -> WKDownload.RedirectPolicy {
        guard let from = response.url, let to = request.url else { return .cancel }
        if isImageURL(to) && (isLocal(from) ? isLocal(to)
            : to.scheme == "https" && from.host == to.host && from.port == to.port) {
            return .allow
        }
        let id = ObjectIdentifier(download)
        if downloads[id] != nil {
            discard(id, in: download.webView?.window,
                    detail: "The image redirects outside its original site or to an unsupported URL. Try opening or saving it in your browser.")
        }
        return .cancel
    }

    func downloadDidFinish(_ download: WKDownload) {
        let id = ObjectIdentifier(download)
        guard let entry = downloads[id] else { return }
        let owner = download.webView?.window
        let file = entry.directory.appendingPathComponent("image")
        guard let size = try? file.resourceValues(forKeys: [.fileSizeKey]).fileSize, size <= Self.maxBytes,
              let source = CGImageSourceCreateWithURL(file as CFURL, nil),
              let type = CGImageSourceGetType(source), let imageType = UTType(type as String),
              imageType.conforms(to: .image) else {
            discard(id, in: owner)
            return
        }
        let stem = (entry.name as NSString).deletingPathExtension
        let name = stem.isEmpty || stem == "." || stem == ".." ? "Image" : stem
        let filename = name + (imageType.preferredFilenameExtension.map { ".\($0)" } ?? "")
        if entry.save {
            guard let data = try? Data(contentsOf: file) else {
                discard(id, in: owner)
                return
            }
            removeDownload(id)
            let panel = NSSavePanel()
            panel.allowedContentTypes = [imageType]
            panel.nameFieldStringValue = filename
            let complete: (NSApplication.ModalResponse) -> Void = { result in
                guard result == .OK, let destination = panel.url else { return }
                do { try data.write(to: destination, options: .atomic) }
                catch { self.showError(in: owner) }
            }
            if let owner { panel.beginSheetModal(for: owner, completionHandler: complete) }
            else { panel.begin(completionHandler: complete) }
            return
        }
        let directory = entry.directory
        let opened = directory.appendingPathComponent(filename)
        do {
            try FileManager.default.moveItem(at: file, to: opened)
        } catch {
            discard(id, in: owner)
            return
        }
        downloads.removeValue(forKey: id)
        guard NSWorkspace.shared.open(opened) else {
            try? FileManager.default.removeItem(at: directory)
            showError(in: download.webView?.window)
            return
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 60) {
            try? FileManager.default.removeItem(at: directory)
        }
    }

    func download(_ download: WKDownload, didFailWithError error: any Error, resumeData: Data?) {
        let id = ObjectIdentifier(download)
        guard downloads[id] != nil else { return }
        discard(id, in: download.webView?.window)
    }

    private func removeDownload(_ id: ObjectIdentifier) {
        if let entry = downloads.removeValue(forKey: id) {
            try? FileManager.default.removeItem(at: entry.directory)
        }
    }

    private func discard(_ id: ObjectIdentifier, in window: NSWindow?, detail: String? = nil) {
        removeDownload(id)
        if let detail { showError(in: window, detail: detail) }
        else { showError(in: window) }
    }

    private func showError(in window: NSWindow?,
                           detail: String = "The image may be unavailable, unsupported, or larger than 16 MB.") {
        let alert = makeAlert("Could not open or save this image.", detail)
        if let window { alert.beginSheetModal(for: window) }
        else { alert.runModal() }
    }
}

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate, NSMenuItemValidation, NSWindowDelegate, WKNavigationDelegate, WKUIDelegate {
    private let port = 8471
    private let titlebarHeight = 52
    private let windowControlsWidth = 96
    private var statusItem: NSStatusItem!
    private var server: Process?
    private var logHandle: FileHandle?
    private var restarting = false
    private var choosingProject = false
    private var window: NSWindow?
    private var titlebarDragView: NSView?
    private var fullScreenLayout = false
    private var webView: WKWebView?
    private var serviceReady = false
    private var openingInterfaceFor: Process?
    private var serverToken: String?
    private var serverExecutable: URL {
        #if NXA_MULTICALL
        Bundle.main.bundleURL.appendingPathComponent("Contents/Resources/nxa")
        #else
        Bundle.main.bundleURL.appendingPathComponent("Contents/Resources/nxa-server")
        #endif
    }
    private var serverCommand: [String] {
        #if NXA_MULTICALL
        ["server"]
        #else
        []
        #endif
    }
    private var logURL: URL {
        FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Logs/nxa/server.log")
    }
    private var supportURL: URL {
        FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support/nxa/desktop", isDirectory: true)
    }
    private func localURL(_ path: String) -> URL {
        URL(string: "http://127.0.0.1:\(port)\(path)")!
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.accessory)
        installMainMenu()
        statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        statusItem.button?.image = NSImage(
            systemSymbolName: "sparkle",
            accessibilityDescription: "nxa"
        )
        rebuildMenu()
        openInterface()
    }

    func applicationWillTerminate(_ notification: Notification) {
        server?.terminate()
        serverToken = nil
        try? logHandle?.close()
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        openInterface()
        return true
    }

    func application(_ application: NSApplication, open urls: [URL]) {
        if urls.contains(where: { $0.absoluteString == "nxa://open-project" }) {
            chooseProject()
        }
    }

    private func rebuildMenu() {
        let menu = NSMenu()
        let statusTitle = serviceReady ? "Service Running" : server?.isRunning == true ? "Service Starting" : "Service Stopped"
        let status = NSMenuItem(title: statusTitle, action: nil, keyEquivalent: "")
        status.isEnabled = false
        menu.addItem(status)
        menu.addItem(.separator())
        menu.addItem(item("Open nxa", #selector(openInterface)))
        menu.addItem(item("Open in Default Browser", #selector(openInDefaultBrowser)))
        menu.addItem(item("Open Project…", #selector(chooseProject)))
        menu.addItem(item("Restart Service", #selector(restartServer)))
        menu.addItem(item("View Service Log", #selector(showLog)))
        menu.addItem(.separator())
        menu.addItem(item("About nxa", #selector(showAbout)))
        menu.addItem(item("Quit nxa", #selector(quit)))
        statusItem.menu = menu
        statusItem.button?.toolTip = server?.isRunning == true ? "nxa is running" : "nxa is stopped"
    }

    private func item(_ title: String, _ action: Selector, key: String = "") -> NSMenuItem {
        let result = NSMenuItem(title: title, action: action, keyEquivalent: key)
        result.target = self
        return result
    }

    private func installMainMenu() {
        let main = NSMenu()
        let nxa = NSMenu(title: "nxa")
        nxa.addItem(item("About nxa", #selector(showAbout)))
        nxa.addItem(.separator())
        nxa.addItem(item("Settings…", #selector(openWorkspaceSettings), key: ","))
        nxa.addItem(.separator())
        nxa.addItem(item("Quit nxa", #selector(quit), key: "q"))

        // Leave these targets unset so AppKit routes actions to WebKit or to
        // the native field editor, depending on what currently has focus.
        let edit = NSMenu(title: "Edit")
        edit.addItem(withTitle: "Undo", action: NSSelectorFromString("undo:"), keyEquivalent: "z")
        let redo = edit.addItem(withTitle: "Redo", action: NSSelectorFromString("redo:"), keyEquivalent: "z")
        redo.keyEquivalentModifierMask = [.command, .shift]
        edit.addItem(.separator())
        edit.addItem(withTitle: "Cut", action: #selector(NSText.cut(_:)), keyEquivalent: "x")
        edit.addItem(withTitle: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
        edit.addItem(withTitle: "Paste", action: #selector(NSText.paste(_:)), keyEquivalent: "v")
        edit.addItem(withTitle: "Select All", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a")

        let windows = NSMenu(title: "Window")
        windows.addItem(withTitle: "Close Window", action: #selector(NSWindow.performClose(_:)), keyEquivalent: "w")
        windows.addItem(withTitle: "Minimize", action: #selector(NSWindow.performMiniaturize(_:)), keyEquivalent: "m")
        let fullScreen = windows.addItem(
            withTitle: "Toggle Full Screen", action: #selector(NSWindow.toggleFullScreen(_:)), keyEquivalent: "f"
        )
        fullScreen.keyEquivalentModifierMask = [.command, .control]
        addSubmenu(nxa, to: main)
        addSubmenu(edit, to: main)
        addSubmenu(windows, to: main)
        NSApp.mainMenu = main
        NSApp.windowsMenu = windows
    }

    private func addSubmenu(_ submenu: NSMenu, to main: NSMenu) {
        let entry = NSMenuItem(title: submenu.title, action: nil, keyEquivalent: "")
        entry.submenu = submenu
        main.addItem(entry)
    }

    func validateMenuItem(_ menuItem: NSMenuItem) -> Bool {
        if menuItem.action == #selector(openInDefaultBrowser) {
            return serviceReady && !restarting && openingInterfaceFor !== server
        }
        if menuItem.action == #selector(openWorkspaceSettings) {
            return webView != nil && window?.isKeyWindow == true
        }
        return true
    }

    private var pendingExecution: [String]?
    // nil keeps the saved project; an empty selection returns to launch defaults.
    private var pendingProject: String?

    private func isImageDigest(_ value: String) -> Bool {
        value.utf8.count <= 512 &&
            value.range(of: #"^(?:[a-z0-9][a-z0-9._:/-]*@)?sha256:[a-fA-F0-9]{64}\z"#, options: .regularExpression) != nil
    }

    private func validExecution(_ args: [String]) -> Bool {
        guard args.count >= 4, args[0] == "--execution",
              args[2] == "--network", args[3] == "enabled" || args[3] == "disabled" else { return false }
        if args[1] == "local" {
            var index = 4
            var strict = false
            var permissionMode: String?
            while index < args.count {
                switch args[index] {
                case "--strict-tools":
                    guard !strict else { return false }
                    strict = true
                    index += 1
                case "--permission-mode":
                    guard permissionMode == nil, index + 1 < args.count else { return false }
                    let value = args[index + 1]
                    // Desktop preferences only persist choices offered by the
                    // execution form. Native mode requires operator configuration.
                    guard value == "strict" || value == "development" else { return false }
                    permissionMode = value
                    index += 2
                default:
                    return false
                }
            }
            if strict, let permissionMode, permissionMode != "strict" { return false }
            return true
        }
        guard args[1] == "container", !args.contains("--permission-mode"), !args.contains("--strict-tools"),
            args.count == 8 || args.count == 10 || args.count == 11,
            args[4] == "--gateway-image", args[6] == "--container-image",
            isImageDigest(args[5]), isImageDigest(args[7]) else { return false }
        if args.count == 8 { return true } // Previously saved desktop options.
        let prefix = "NXA_CONTAINER_LIMITS="
        guard args[9].hasPrefix(prefix) else { return false }
        let limits = args[9].dropFirst(prefix.count).components(separatedBy: ":")
        guard limits.count == 3, let cpu = Int(limits[0]), (1...64).contains(cpu),
              let memory = Int(limits[1]), (1...256).contains(memory),
              let pids = Int(limits[2]), (32...4096).contains(pids) else { return false }
        if args.count == 10 { return args[8] == "NXA_CONTAINER_ALLOCATION=dedicated" }
        return args[8] == "NXA_CONTAINER_ALLOCATION=shared" &&
            args[10].range(of: #"^NXA_CONTAINER_MOUNTS=project-[0-9]{1,20}:(ro|rw)(,project-[0-9]{1,20}:(ro|rw))*\z"#, options: .regularExpression) != nil
    }

    private func permissionMode(in args: [String]) -> String? {
        guard let index = args.firstIndex(of: "--permission-mode"), index + 1 < args.count else { return nil }
        return args[index + 1]
    }

    private func startServer() {
        guard server == nil else { return }
        serviceReady = false
        showStartup("Preparing workspace…")
        do {
            try FileManager.default.createDirectory(at: supportURL, withIntermediateDirectories: true)
            try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: supportURL.path)
            try FileManager.default.createDirectory(
                at: logURL.deletingLastPathComponent(),
                withIntermediateDirectories: true
            )
            if !FileManager.default.fileExists(atPath: logURL.path) {
                FileManager.default.createFile(atPath: logURL.path, contents: nil)
            }
            try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: logURL.path)
            logHandle = try FileHandle(forWritingTo: logURL)
            try logHandle?.seekToEnd()

            // Keep existing browser logins valid across service restarts in this app run.
            let token = try serverToken ?? randomHex()
            serverToken = token
            let process = Process()
            process.executableURL = serverExecutable
            var arguments = serverCommand + [
                "--port", String(port),
                "--auth-token-env", "NXA_DESKTOP_SERVER_TOKEN",
                "--session-store", supportURL.deletingLastPathComponent().appendingPathComponent("sessions").path,
            ]
            var environment = ProcessInfo.processInfo.environment
            arguments += ["--tools", "real"]
            if pendingProject != "",
               let root = pendingProject ?? UserDefaults.standard.string(forKey: "projectRoot") {
                arguments += ["--tools-root", root]
            }
            if let execution = pendingExecution ?? UserDefaults.standard.stringArray(forKey: "executionOptions") {
                guard validExecution(execution) else {
                    showStartup("Invalid execution settings", detail: "Check the saved backend and image digests.")
                    return
                }
                arguments += execution.prefix(8)
                if execution[1] == "local" && execution.count == 4 {
                    arguments += ["--permission-mode", "development"]
                }
                if execution.count > 8 {
                    environment.removeValue(forKey: "NXA_CONTAINER_PROJECTS")
                    environment.removeValue(forKey: "NXA_CONTAINER_MOUNTS")
                    for assignment in execution.dropFirst(8) {
                        let pair = assignment.components(separatedBy: "=")
                        environment[pair[0]] = pair[1]
                    }
                }
            }
            process.arguments = arguments
            environment["NXA_DESKTOP_SERVER_TOKEN"] = token
            environment["NXA_DESKTOP_LAUNCHER"] = "1"
            process.environment = environment
            process.standardOutput = logHandle
            process.standardError = logHandle
            process.terminationHandler = { [weak self] process in
                Task { @MainActor in
                    guard let self, self.server === process else { return }
                    self.server = nil
                    self.serviceReady = false
                    self.rebuildMenu()
                    if !self.restarting {
                        if self.pendingProject == nil { self.pendingExecution = nil }
                        self.showStartup(
                            "nxa service stopped",
                            detail: "If your session store contains old or mixed history, back it up and reset it. Otherwise try again, check the configured execution mode, or view the service log from the menu bar."
                        )
                    }
                }
            }
            try process.run()
            server = process
            rebuildMenu()
            Task { await waitUntilReadyAndOpen(process) }
        } catch {
            server = nil
            rebuildMenu()
            showStartup("nxa service failed to start", detail: error.localizedDescription)
        }
    }

    private func isCurrent(_ process: Process) -> Bool {
        server === process && !restarting
    }

    private func waitUntilReadyAndOpen(_ process: Process) async {
        let healthURL = localURL("/health")
        let started = ContinuousClock.now
        var showedDelay = false
        while true {
            guard isCurrent(process), process.isRunning else { return }
            do {
                let request = URLRequest(url: healthURL, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 2)
                let (_, response) = try await URLSession.shared.data(for: request)
                if (response as? HTTPURLResponse)?.statusCode == 200, isCurrent(process), process.isRunning {
                    #if NXA_MULTICALL
                    guard await ownsServerListener() else { return }
                    #endif
                    serviceReady = true
                    if let project = pendingProject {
                        UserDefaults.standard.set(project.isEmpty ? nil : project, forKey: "projectRoot")
                        pendingProject = nil
                    }
                    if let execution = pendingExecution {
                        UserDefaults.standard.set(execution, forKey: "executionOptions")
                        pendingExecution = nil
                    }
                    rebuildMenu()
                    await loadWorkspace()
                    return
                }
            } catch {
                // The local listener may not be ready yet.
            }
            guard isCurrent(process), process.isRunning else { return }
            let waiting = ContinuousClock.now - started > .seconds(5)
            if waiting && !showedDelay {
                showedDelay = true
                showStartup("Still waiting for nxa", detail: "Check for a macOS project-access prompt, choose another project, or check the service log.")
            }
            try? await Task.sleep(for: .milliseconds(waiting ? 2000 : 250))
        }
    }

    @objc private func openInterface() {
        let window = workspaceWindow()
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
        window.makeKeyAndOrderFront(nil)
        if !restarting && server == nil { startServer() }
        else if serviceReady { Task { await loadWorkspace() } }
    }

    @objc private func openWorkspaceSettings() {
        guard let webView, window?.isKeyWindow == true else { return }
        webView.evaluateJavaScript("""
            (() => {
                if (!document.querySelector('dialog[open]')) {
                    document.getElementById('open-settings')?.click();
                }
            })()
            """, completionHandler: nil)
    }

    func windowWillClose(_ notification: Notification) {
        // Closing the workspace leaves the status-bar helper and service
        // running. Restore the accessory policy once the window is hidden.
        DispatchQueue.main.async { [weak self] in
            if self?.window?.isVisible == false {
                NSApp.setActivationPolicy(.accessory)
            }
        }
    }

    @objc private func openInDefaultBrowser() {
        guard serviceReady, !restarting, let process = server,
              openingInterfaceFor !== process else { return }
        openingInterfaceFor = process
        Task {
            defer { if openingInterfaceFor === process { openingInterfaceFor = nil } }
            do {
                let code = try await issueLoginCode()
                guard isCurrent(process), serviceReady else { return }
                if !NSWorkspace.shared.open(loginURL(code, embedded: false)) {
                    showError("Could Not Open nxa", detail: "macOS could not open the default browser.")
                }
            } catch {
                if isCurrent(process) {
                    showError("Could Not Open nxa", detail: "The local service could not prepare automatic sign-in.")
                }
            }
        }
    }

    private func loadWorkspace() async {
        guard serviceReady, !restarting, webView == nil, let process = server,
              openingInterfaceFor !== process else { return }
        openingInterfaceFor = process
        defer { if openingInterfaceFor === process { openingInterfaceFor = nil } }
        do {
            let code = try await issueLoginCode()
            guard isCurrent(process), serviceReady else { return }
            let configuration = WKWebViewConfiguration()
            let controller = configuration.userContentController
            controller.add(TitlebarDragHandler(), contentWorld: .defaultClient, name: "dragTitlebar")
            let origin = localURL("")
            controller.add(ImageMenuHandler(origin: origin), contentWorld: .defaultClient, name: "imageMenu")
            controller.addUserScript(WKUserScript(source: ImageMenuHandler.script, injectionTime: .atDocumentEnd,
                                                  forMainFrameOnly: true, in: .defaultClient))
            controller.addUserScript(WKUserScript(
                source: """
                    document.documentElement.classList.add('macos-app');
                    \(titlebarLayoutScript)
                    document.addEventListener('mousedown', event => {
                        if (!event.isTrusted || event.button !== 0 ||
                            !document.documentElement.classList.contains('macos-workspace')) return;
                        const target = event.target;
                        if (!(target instanceof Element)) return;
                        const header = target.closest('.topbar') &&
                            !target.closest('button, a, input, select, textarea, [role="button"], [contenteditable]');
                        const sidebar = target.id === 'sidebar' && event.clientY < \(titlebarHeight);
                        if (!header && !sidebar) return;
                        event.preventDefault();
                        window.webkit.messageHandlers.dragTitlebar.postMessage(null);
                    });
                    """,
                injectionTime: .atDocumentStart,
                forMainFrameOnly: true,
                in: .defaultClient
            ))
            let view = WorkspaceWebView(frame: .zero, configuration: configuration)
            view.navigationDelegate = self
            view.uiDelegate = self
            webView = view
            view.frame = workspaceWindow().contentView?.bounds ?? .zero
            view.load(URLRequest(url: loginURL(code, embedded: true)))
        } catch {
            if server === process, !restarting {
                showStartup("Could not sign in", detail: "Try again or check the service log.")
            }
        }
    }

    private func loginURL(_ code: String, embedded: Bool) -> URL {
        // Always navigate to a fresh document, even when the browser reuses a tab.
        let launch = embedded ? "" : "&launch=\(UUID().uuidString)"
        return URL(string: "http://127.0.0.1:\(port)/?desktop=\(embedded ? "app" : "1")\(launch)#nxa-login=\(code)")!
    }

    private func workspaceWindow() -> NSWindow {
        if let window { return window }
        let created = WorkspaceWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1100, height: 760),
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered, defer: false
        )
        created.title = "nxa"
        created.titleVisibility = .hidden
        created.titlebarAppearsTransparent = true
        // The unified toolbar gives the system buttons more top and left
        // padding without overriding AppKit's button frames or actions.
        created.toolbarStyle = .unified
        created.toolbar = NSToolbar(identifier: "NxaWorkspaceToolbar")
        created.titlebarSeparatorStyle = .none
        created.collectionBehavior.insert(.fullScreenPrimary)
        created.delegate = self
        created.isReleasedWhenClosed = false
        created.minSize = NSSize(width: 480, height: 420)
        created.center()
        created.setFrameAutosaveName("NxaWorkspace")
        window = created
        return created
    }

    private var titlebarLayoutScript: String {
        """
        document.documentElement.classList.toggle('macos-workspace', \(!fullScreenLayout));
        document.documentElement.style.setProperty('--macos-titlebar-height', '\(fullScreenLayout ? 0 : titlebarHeight)px');
        document.documentElement.style.setProperty('--macos-window-controls-width', '\(windowControlsWidth)px');
        """
    }

    private func updateWebTitlebar() {
        webView?.evaluateJavaScript(titlebarLayoutScript, in: nil, in: .defaultClient, completionHandler: nil)
    }

    private func setFullScreenLayout(_ enabled: Bool) {
        guard let window else { return }
        fullScreenLayout = enabled
        if enabled {
            // Let AppKit place the workspace below system chrome when it is
            // revealed at the top of the full-screen Space.
            window.styleMask.remove(.fullSizeContentView)
            window.titlebarAppearsTransparent = false
            window.toolbar?.isVisible = false
        } else {
            window.styleMask.insert(.fullSizeContentView)
            window.titlebarAppearsTransparent = true
            window.toolbar?.isVisible = true
        }
        titlebarDragView?.isHidden = enabled
        updateWebTitlebar()
    }

    func windowWillEnterFullScreen(_ notification: Notification) {
        setFullScreenLayout(true)
    }

    func windowDidExitFullScreen(_ notification: Notification) {
        setFullScreenLayout(false)
    }

    func windowDidFailToEnterFullScreen(_ window: NSWindow) {
        setFullScreenLayout(false)
    }

    private func showWindowContent(_ view: NSView) {
        let container = NSView()
        let dragRegion = TitlebarDragView()
        dragRegion.isHidden = fullScreenLayout
        titlebarDragView = dragRegion
        view.translatesAutoresizingMaskIntoConstraints = false
        dragRegion.translatesAutoresizingMaskIntoConstraints = false
        container.addSubview(view)
        // Keep native dragging beside the system buttons, without covering
        // the WebKit controls that share the right side of the title bar.
        container.addSubview(dragRegion)
        NSLayoutConstraint.activate([
            view.topAnchor.constraint(equalTo: container.topAnchor),
            view.leadingAnchor.constraint(equalTo: container.leadingAnchor),
            view.trailingAnchor.constraint(equalTo: container.trailingAnchor),
            view.bottomAnchor.constraint(equalTo: container.bottomAnchor),
            dragRegion.topAnchor.constraint(equalTo: container.topAnchor),
            dragRegion.leadingAnchor.constraint(equalTo: container.leadingAnchor),
            dragRegion.widthAnchor.constraint(equalToConstant: CGFloat(windowControlsWidth)),
            dragRegion.heightAnchor.constraint(equalToConstant: CGFloat(titlebarHeight)),
        ])
        workspaceWindow().contentView = container
    }

    private func showStartup(_ title: String, detail: String? = nil) {
        webView?.stopLoading()
        webView = nil
        let view = NSView()
        view.appearance = NSAppearance(named: .darkAqua)
        view.wantsLayer = true
        view.layer?.backgroundColor = NSColor(srgbRed: 20/255, green: 23/255, blue: 25/255, alpha: 1).cgColor
        let icon = NSImageView(image: NSApp.applicationIconImage)
        icon.widthAnchor.constraint(equalToConstant: 72).isActive = true
        icon.heightAnchor.constraint(equalToConstant: 72).isActive = true
        let name = NSTextField(labelWithString: "nxa")
        name.font = .systemFont(ofSize: 32, weight: .semibold)
        let heading = NSTextField(labelWithString: title)
        heading.font = .systemFont(ofSize: 16)
        let stack = NSStackView(views: [icon, name, heading])
        stack.orientation = .vertical
        stack.alignment = .centerX
        stack.spacing = 14
        if let detail {
            let message = NSTextField(wrappingLabelWithString: detail)
            message.textColor = .secondaryLabelColor
            message.alignment = .center
            stack.addArrangedSubview(message)
            stack.addArrangedSubview(NSStackView(views: [
                NSButton(title: "Try Again", target: self, action: #selector(openInterface)),
                NSButton(title: "Choose Project…", target: self, action: #selector(chooseProject)),
                NSButton(title: "View Service Log", target: self, action: #selector(showLog)),
            ]))
            if pendingProject != nil || UserDefaults.standard.string(forKey: "projectRoot") != nil {
                stack.addArrangedSubview(NSButton(title: "Use Default Workspace", target: self,
                                                 action: #selector(useDefaultWorkspace)))
            }
        } else {
            let rail = NSView()
            rail.wantsLayer = true
            rail.widthAnchor.constraint(equalToConstant: 200).isActive = true
            rail.heightAnchor.constraint(equalToConstant: 3).isActive = true
            rail.layer?.backgroundColor = NSColor.darkGray.cgColor
            let bar = CALayer()
            bar.frame = CGRect(x: 75, y: 0, width: 50, height: 3)
            bar.backgroundColor = NSColor(srgbRed: 102/255, green: 225/255, blue: 164/255, alpha: 1).cgColor
            rail.layer?.addSublayer(bar)
            if !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion {
                let slide = CABasicAnimation(keyPath: "position.x")
                slide.fromValue = 25
                slide.toValue = 175
                slide.duration = 1
                slide.autoreverses = true
                slide.repeatCount = .infinity
                slide.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
                bar.add(slide, forKey: "activity")
            }
            stack.addArrangedSubview(rail)
        }
        stack.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            stack.centerYAnchor.constraint(equalTo: view.centerYAnchor),
            stack.widthAnchor.constraint(lessThanOrEqualToConstant: 420),
            stack.leadingAnchor.constraint(greaterThanOrEqualTo: view.leadingAnchor, constant: 20),
        ])
        showWindowContent(view)
    }

    private func isWorkspaceURL(_ url: URL) -> Bool {
        url.scheme == "http" && url.host == "127.0.0.1" && url.port == port
    }

    private func queryValue(_ url: URL, _ name: String) -> String? {
        guard let query = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems,
              query.count == 1, query[0].name == name else { return nil }
        return query[0].value
    }

    func webView(_ view: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
        guard webView === view, let url = action.request.url else { return .cancel }
        if isWorkspaceURL(url) { return .allow }
        guard action.sourceFrame.isMainFrame, action.navigationType == .linkActivated,
              let source = action.sourceFrame.request.url, isWorkspaceURL(source) else { return .cancel }
        if url.scheme == "nxa", url.host == "reveal-project", url.path.isEmpty {
            await revealProjectInFinder(url)
            return .cancel
        }
        if url.scheme == "nxa", url.host == "execution" {
            guard serviceReady, !restarting, let window,
                  let args = queryValue(url, "args")?.components(separatedBy: ";"), validExecution(args)
            else { return .cancel }
            // A link may also originate in rendered conversation content.
            let mode = permissionMode(in: args)
            let localDetail = args.contains("--strict-tools") || mode == "strict"
                ? "Ask before edits and commands."
                : "Automatic project access."
            let alert = makeAlert(
                "Restart with \(args[1]) execution?",
                "Tool network: \(args[3]). Saved sessions can be reopened. Restarting interrupts running tasks in all windows."
                    + (args.count >= 8 ? "\nGateway: \(args[5])\nWorkload: \(args[7])\n" + args.dropFirst(8).joined(separator: "\n")
                        : "\nTools will run on this Mac. " + localDetail)
                    + (args.count == 11 ? "\nShell can access all selected mounts." : "")
            )
            alert.addButton(withTitle: "Cancel")
            alert.addButton(withTitle: "Restart Service")
            if await alert.beginSheetModal(for: window) == .alertSecondButtonReturn,
               serviceReady, !restarting, webView === view {
                pendingExecution = args
                restartService(project: nil)
            }
            return .cancel
        }
        switch url.absoluteString {
        case "nxa://open-project": chooseProject()
        case "nxa://sign-in":
            showStartup("Signing in…")
            openInterface()
        default:
            if url.scheme == "http" || url.scheme == "https" { NSWorkspace.shared.open(url) }
        }
        return .cancel
    }

    private func revealProjectInFinder(_ actionURL: URL) async {
        guard let serverToken, let window, window.isVisible,
              let id = queryValue(actionURL, "id"),
              id == "default" || id.range(of: #"^project-[0-9]{1,20}$"#, options: .regularExpression) != nil
        else { return }
        #if NXA_MULTICALL
        guard await ownsServerListener() else { return }
        #endif
        var request = URLRequest(url: localURL("/projects"), timeoutInterval: 4)
        request.setValue("Bearer \(serverToken)", forHTTPHeaderField: "Authorization")
        do {
            let (data, response) = try await URLSession.shared.data(for: request)
            guard (response as? HTTPURLResponse)?.statusCode == 200 else { throw URLError(.badServerResponse) }
            guard let root = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                throw URLError(.badServerResponse)
            }
            func project(_ value: Any) throws -> (id: String, path: String) {
                guard let object = value as? [String: Any],
                      let id = object["id"] as? String, let path = object["path"] as? String else {
                    throw URLError(.badServerResponse)
                }
                return (id, path)
            }
            guard let rawProjects = root["projects"] as? [Any] else { throw URLError(.badServerResponse) }
            let isDefault = id == "default"
            let defaultProject = try root["default"].flatMap { $0 is NSNull ? nil : $0 }.map(project)
            var path = isDefault ? defaultProject?.path : nil
            for value in rawProjects {
                let item = try project(value)
                if !isDefault, path == nil, item.id == id { path = item.path }
            }
            guard let path, path.hasPrefix("/") else { throw URLError(.fileDoesNotExist) }
            let folder = URL(fileURLWithPath: path, isDirectory: true)
            guard try folder.resourceValues(forKeys: [.isDirectoryKey]).isDirectory == true else {
                throw URLError(.fileDoesNotExist)
            }
            NSWorkspace.shared.activateFileViewerSelecting([folder])
        } catch {
            let alert = makeAlert("Could not reveal this project in Finder.",
                                  "The project folder may no longer be available.")
            _ = await alert.beginSheetModal(for: window)
        }
    }

    func webView(_ view: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
                 for action: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
        if let url = action.request.url, isWorkspaceURL(url) { view.load(action.request) }
        return nil
    }

    func webView(_ view: WKWebView, decidePolicyFor response: WKNavigationResponse) async -> WKNavigationResponsePolicy {
        guard let url = response.response.url, isWorkspaceURL(url) else { return .cancel }
        return .allow
    }

    func webView(_ view: WKWebView, didFinish navigation: WKNavigation!) {
        guard view === webView else { return }
        if view.superview == nil { showWindowContent(view) }
        updateWebTitlebar()
    }

    func webView(_ view: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        webView(view, didFailProvisionalNavigation: navigation, withError: error)
    }

    func webView(_ view: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        guard webView === view, (error as NSError).code != NSURLErrorCancelled else { return }
        showStartup("Could not open the workspace", detail: "Try again or check the service log.")
    }

    func webViewWebContentProcessDidTerminate(_ view: WKWebView) {
        if webView === view {
            showStartup("The workspace closed unexpectedly", detail: "Try again to reopen it.")
        }
    }

    private func frameWindow(_ frame: WKFrameInfo) -> NSWindow? {
        guard frame.isMainFrame, let url = frame.request.url, isWorkspaceURL(url),
              let window, window.isVisible else { return nil }
        return window
    }

    func webView(_ view: WKWebView, runJavaScriptConfirmPanelWithMessage message: String,
                 initiatedByFrame frame: WKFrameInfo) async -> Bool {
        guard let window = frameWindow(frame) else { return false }
        let alert = NSAlert()
        alert.messageText = message
        alert.addButton(withTitle: "Continue")
        alert.addButton(withTitle: "Cancel")
        return await alert.beginSheetModal(for: window) == .alertFirstButtonReturn
    }

    func webView(_ view: WKWebView, runOpenPanelWith parameters: WKOpenPanelParameters,
                 initiatedByFrame frame: WKFrameInfo) async -> [URL]? {
        guard let window = frameWindow(frame) else { return nil }
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = parameters.allowsDirectories
        panel.allowsMultipleSelection = parameters.allowsMultipleSelection
        return await panel.beginSheetModal(for: window) == .OK ? panel.urls : nil
    }

    #if NXA_MULTICALL
    // The public health route alone cannot establish which process owns
    // the port. Never present the desktop credential to another listener.
    private func ownsServerListener() async -> Bool {
        guard let process = server, isCurrent(process), process.isRunning else { return false }
        let port = self.port
        let pid = process.processIdentifier
        let owned = await Task.detached {
            Self.listeners(port)?.filter { !$0.hasPrefix("f") }
                == ["p\(pid)", "u\(getuid())", "n127.0.0.1:\(port)"]
        }.value
        return owned && isCurrent(process) && process.isRunning
    }
    #endif

    private func issueLoginCode() async throws -> String {
        guard let serverToken else {
            throw NSError(domain: "nxaDesktop", code: 2)
        }
        #if NXA_MULTICALL
        guard await ownsServerListener() else { throw NSError(domain: "nxaDesktop", code: 3) }
        #endif
        let code = try randomHex()
        var request = URLRequest(url: localURL("/desktop-login/issue"))
        request.httpMethod = "POST"
        request.setValue("Bearer \(serverToken)", forHTTPHeaderField: "Authorization")
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = try JSONSerialization.data(withJSONObject: ["code": code])
        request.timeoutInterval = 5
        let (_, response) = try await URLSession.shared.data(for: request)
        guard (response as? HTTPURLResponse)?.statusCode == 204 else {
            throw NSError(domain: "nxaDesktop", code: 1)
        }
        return code
    }

    @objc private func restartServer() {
        restartService(project: nil)
    }

    private func restartService(project: String?) {
        guard !restarting else { return }
        restarting = true
        serviceReady = false
        rebuildMenu()
        showStartup("Restarting workspace…")
        let process = server
        if process?.isRunning == true { process?.terminate() }
        let port = self.port
        Task {
            // Let the managed child's termination handler clear it first.
            for _ in 0..<50 {
                if server == nil { break }
                try? await Task.sleep(for: .milliseconds(100))
            }
            guard server == nil else {
                restarting = false
                showError("Could Not Restart nxa", detail: "The previous service did not stop. Check the service log.")
                return
            }
            let failure = await Task.detached { Self.releasePort(port) }.value
            restarting = false
            if let failure {
                showError("Could Not Restart nxa", detail: failure)
                return
            }
            if let project {
                pendingProject = project
                pendingExecution = nil
                // A different startup project must not inherit cross-project grants.
                if project != UserDefaults.standard.string(forKey: "projectRoot"),
                   var options = UserDefaults.standard.stringArray(forKey: "executionOptions"),
                   options.count == 11, validExecution(options) {
                    options[8] = "NXA_CONTAINER_ALLOCATION=dedicated"
                    options.removeLast()
                    pendingExecution = options
                }
            }
            startServer()
        }
    }

    @objc private func useDefaultWorkspace() {
        restartService(project: "")
    }

    @objc private func chooseProject() {
        guard !choosingProject, !restarting else { return }
        choosingProject = true
        defer { choosingProject = false }
        NSApp.activate(ignoringOtherApps: true)
        let picker = NSOpenPanel()
        picker.title = "Open Project"
        picker.message = "Choose a project folder to enable the configured tools for it. Restarting nxa interrupts any running tasks."
        picker.prompt = "Open and Restart"
        picker.canChooseDirectories = true
        picker.canChooseFiles = false
        guard picker.runModal() == .OK, let folder = picker.url else { return }

        let validator = Process()
        validator.executableURL = serverExecutable
        validator.arguments = serverCommand + ["--check-project-root", folder.path]
        validator.standardError = FileHandle.nullDevice
        do {
            try validator.run()
            validator.waitUntilExit()
            guard validator.terminationStatus == 0 else {
                showError("Could Not Open Project", detail: "Choose an accessible project folder, not your home or a protected directory.")
                return
            }
            restartService(project: folder.path)
        } catch {
            showError("Could Not Validate Project", detail: error.localizedDescription)
        }
    }

    nonisolated private static func lsof(_ arguments: [String]) -> (Int32, String)? {
        let process = Process()
        let output = Pipe()
        process.executableURL = URL(fileURLWithPath: "/usr/sbin/lsof")
        process.arguments = arguments
        process.standardOutput = output
        process.standardError = FileHandle.nullDevice
        do { try process.run() } catch { return nil }
        let data = output.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        return (process.terminationStatus, String(decoding: data, as: UTF8.self))
    }

    nonisolated private static func listeners(_ port: Int) -> [String]? {
        guard let (status, output) = lsof(["-nP", "-iTCP:\(port)", "-sTCP:LISTEN", "-Fpun"])
        else { return nil }
        if status == 1, output.isEmpty { return [] }
        return status == 0 ? output.components(separatedBy: "\n").filter { !$0.isEmpty } : nil
    }

    nonisolated private static func releasePort(_ port: Int) -> String? {
        guard let entries = listeners(port) else { return "Could not check whether TCP port \(port) is in use." }
        if entries.isEmpty { return nil }
        let conflict = "TCP port \(port) is in use by another service. That process was left running."
        #if NXA_MULTICALL
        // Restart has already stopped the child this launcher owns. Another
        // listener could be a user's CLI Server or a different app bundle.
        return conflict
        #else
        let pids = entries.filter { $0.hasPrefix("p") }
        let users = entries.filter { $0.hasPrefix("u") }
        let sockets = entries.filter { $0.hasPrefix("n") }
        guard pids.count == 1, let pid = Int32(pids[0].dropFirst()), pid > 1,
              users == ["u\(getuid())"], sockets == ["n127.0.0.1:\(port)"],
              let (status, files) = lsof(["-a", "-p", String(pid), "-d", "txt", "-Fn"]),
              status == 0,
              let executable = files.split(separator: "\n").first(where: { $0.hasPrefix("n") }),
              URL(fileURLWithPath: String(executable.dropFirst())).lastPathComponent == "nxa-server",
              listeners(port) == entries
        else { return conflict }
        guard kill(pid, SIGTERM) == 0 || errno == ESRCH else {
            return "Could not stop the previous nxa service using TCP port \(port)."
        }
        for _ in 0..<50 {
            if listeners(port)?.isEmpty == true { return nil }
            Thread.sleep(forTimeInterval: 0.1)
        }
        return "TCP port \(port) was not released. A new service was not started."
        #endif
    }

    @objc private func showLog() {
        NSWorkspace.shared.open(logURL)
    }

    @objc private func showAbout() {
        NSApp.activate(ignoringOtherApps: true)
        NSApp.orderFrontStandardAboutPanel(nil)
    }

    @objc private func quit() {
        NSApp.terminate(nil)
    }

    private func randomHex() throws -> String {
        var bytes = [UInt8](repeating: 0, count: 32)
        let status = SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes)
        guard status == errSecSuccess else {
            throw NSError(domain: NSOSStatusErrorDomain, code: Int(status))
        }
        return bytes.map { String(format: "%02x", $0) }.joined()
    }

    private func showError(_ title: String, detail: String) {
        let alert = makeAlert(title, detail)
        alert.alertStyle = .warning
        alert.addButton(withTitle: "OK")
        alert.runModal()
    }
}

@main
struct NxaApp {
    @MainActor
    static func main() {
        let application = NSApplication.shared
        let delegate = AppDelegate()
        application.delegate = delegate
        withExtendedLifetime(delegate) { application.run() }
    }
}
