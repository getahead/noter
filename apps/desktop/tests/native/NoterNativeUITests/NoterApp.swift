// The app under test: the debug bundle `just native` builds (TEST_RUNNER_NOTER_APP_PATH), launched with the
// command log directory (TEST_RUNNER_NOTER_E2E_LOG_DIR) so what the core ran counts toward the E2E bar, on the
// harness's scripted Mac, engine and models (the launch hooks, NOTER_TEST_FIXTURE): no model, permission or call
// of the machine it runs on is needed.
// Story tests are named after the DESIGN story they prove (`cpt-noter-seq-…` with underscores, docs/HARNESS.md).
import XCTest

final class PermissionBundleTests: XCTestCase {
    // @cpt-dod:cpt-noter-dod-core-engine-capture-pipeline:p1
    func test_cpt_noter_seq_first_run_complete_setup__bundle_deployment_targets_match_capture_minimum() throws {
        let path = try XCTUnwrap(ProcessInfo.processInfo.environment["NOTER_APP_PATH"])
        let bundle = try XCTUnwrap(Bundle(path: path))
        XCTAssertEqual(bundle.object(forInfoDictionaryKey: "LSMinimumSystemVersion") as? String, "14.4")
        for binary in ["noter-desktop", "noter-engine"] {
            let executable = URL(fileURLWithPath: path).appendingPathComponent("Contents/MacOS/\(binary)")
            XCTAssertTrue(FileManager.default.isExecutableFile(atPath: executable.path), "missing embedded \(binary)")
            let process = Process()
            let output = Pipe()
            process.executableURL = URL(fileURLWithPath: "/usr/bin/xcrun")
            process.arguments = ["vtool", "-show-build", executable.path]
            process.standardOutput = output
            try process.run()
            let bytes = output.fileHandleForReading.readDataToEndOfFile()
            process.waitUntilExit()
            XCTAssertEqual(process.terminationStatus, 0)
            let text = String(decoding: bytes, as: UTF8.self)
            let targets = text.split(separator: "\n").compactMap { line -> String? in
                let fields = line.split(whereSeparator: { $0.isWhitespace })
                return fields.first == "minos" ? fields.last.map(String.init) : nil
            }
            XCTAssertFalse(targets.isEmpty, "no Mach-O deployment target for \(binary)")
            XCTAssertTrue(targets.allSatisfy { $0 == "14.4" }, "\(binary) deployment targets: \(targets)")
        }
    }

    // @cpt-dod:cpt-noter-dod-core-first-run-permissions:p1
    func test_cpt_noter_seq_first_run_complete_setup__bundle_permission_descriptions() throws {
        let path = try XCTUnwrap(ProcessInfo.processInfo.environment["NOTER_APP_PATH"])
        let bundle = try XCTUnwrap(Bundle(path: path), "the built Noter app bundle")
        for key in ["NSMicrophoneUsageDescription", "NSCalendarsFullAccessUsageDescription"] {
            let description = try XCTUnwrap(bundle.object(forInfoDictionaryKey: key) as? String, "missing \(key)")
            XCTAssertFalse(description.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, "empty \(key)")
        }
    }
}

class NoterTestCase: XCTestCase {
    var app: XCUIApplication!
    /// The app a test brings to the front to prove Noter does not take focus; hotkeys are typed on it.
    let other = XCUIApplication(bundleIdentifier: "com.apple.finder")

    var home: URL?

    override func setUpWithError() throws {
        continueAfterFailure = false
        let path = try XCTUnwrap(ProcessInfo.processInfo.environment["NOTER_APP_PATH"].flatMap { $0.isEmpty ? nil : $0 }, "NOTER_APP_PATH is not set: run the suite with `just native`")
        app = XCUIApplication(url: URL(fileURLWithPath: path))
        if let dir = ProcessInfo.processInfo.environment["NOTER_E2E_LOG_DIR"] {
            app.launchEnvironment["NOTER_E2E_LOG_DIR"] = dir
        }
        // Each test starts from a fresh home (saved window frames, web storage) and temporary folder (the
        // harness's data folder), so what one test changes never reaches the next one or the Mac's own Noter.
        // The runner is not sandboxed (NoterNativeUITests.entitlements): a sandboxed one launches the app without
        // this environment, on the Mac's own data.
        let home = FileManager.default.temporaryDirectory.appendingPathComponent("noter-home-\(UUID().uuidString)")
        try? FileManager.default.createDirectory(at: home, withIntermediateDirectories: true)
        self.home = home
        app.launchEnvironment["HOME"] = home.path
        app.launchEnvironment["TMPDIR"] = home.path + "/"
        app.launchEnvironment["NOTER_TEST_HOTKEY_FILE"] = hotkeyFile(in: home).path
        app.launchEnvironment["NOTER_TEST_FRAME_STORE"] = home.appendingPathComponent("call-window-frames.json").path
    }

    /// Launches the app on the fixture world (a live call recording, the call “Backend sync” in the library) in
    /// `scenario` (`idle`, `paused-5-min`, `low-disk`, `detected`, `new-meeting`, `call-seems-ended`, `switched-to-local`, `first-call`), or with
    /// `fixture: "none"` as a fresh install.
    func launch(_ scenario: String? = nil, fixture: String = "world") {
        app.launchEnvironment["NOTER_TEST_FIXTURE"] = fixture
        if let scenario { app.launchEnvironment["NOTER_TEST_SCENARIO"] = scenario }
        app.launch()
    }

    // The log is written when the app quits normally.
    override func tearDown() {
        app?.terminate()
        if let home { try? FileManager.default.removeItem(at: home) }
    }

    /// The menu bar extra.
    var statusItem: XCUIElement { app.menuBars.statusItems.firstMatch }

    /// Opens the menu (or returns it when it is already open).
    @discardableResult
    func openMenu(timeout: TimeInterval = 10, file: StaticString = #filePath, line: UInt = #line) -> XCUIElement {
        let deadline = Date().addingTimeInterval(timeout)
        XCTAssertTrue(statusItem.waitForExistence(timeout: min(10, timeout)), "the menu bar extra is not in the menu bar", file: file, line: line)
        let menu = statusItem.menus.firstMatch
        // A click can be lost while the menu bar settles, and a closed menu can stay in the tree with an empty
        // frame. After a timed-out wait, check once more before clicking: a late open would otherwise be toggled shut.
        for _ in 0..<3 {
            if isOpen(menu) { break }
            statusItem.click()
            let remaining = deadline.timeIntervalSinceNow
            if remaining <= 0 { break }
            if waitUntil(min(5, remaining), { isOpen(menu) }) { break }
            let lateOpenWindow = deadline.timeIntervalSinceNow
            if lateOpenWindow <= 0 || waitUntil(min(1, lateOpenWindow), { isOpen(menu) }) { break }
        }
        XCTAssertTrue(isOpen(menu), "the menu did not open", file: file, line: line)
        return menu
    }

    /// Runs `body` as a named activity and prints how long it took ("NOTER-STEP"): a failure that stalls inside a UI
    /// query then shows, in the xcresult and the CI log, which step it was in and how long the steps before it took.
    func step<T>(_ name: String, _ body: () -> T) -> T {
        XCTContext.runActivity(named: name) { _ in
            let start = Date()
            print("NOTER-STEP \(name): start")
            defer { print("NOTER-STEP \(name): \(String(format: "%.1f", Date().timeIntervalSince(start))) s") }
            return body()
        }
    }

    /// Polls `condition` until it holds or `timeout` seconds pass: a bounded wait that issues no UI query of its own.
    func waitUntil(_ timeout: TimeInterval, _ condition: () -> Bool) -> Bool {
        let end = Date().addingTimeInterval(timeout)
        while Date() < end {
            if condition() { return true }
            Thread.sleep(forTimeInterval: 0.2)
        }
        return condition()
    }


    /// Closes the menu with a second click: Escape does not reach a status menu.
    func closeMenu() {
        // Use AXSelected instead of querying the menu, which can disappear between XCTest snapshots.
        if statusItem.isSelected { statusItem.click() }
    }

    /// A closed status menu can stay in the accessibility tree with an empty frame.
    private func isOpen(_ menu: XCUIElement) -> Bool { menu.exists && menu.frame.height > 0 }

    func item(_ title: String, in menu: XCUIElement) -> XCUIElement { menu.menuItems[title] }

    /// An info line of the menu (macOS draws it as a disabled item) that starts with `prefix`.
    func infoLine(_ prefix: String, in menu: XCUIElement) -> XCUIElement {
        menu.menuItems.matching(NSPredicate(format: "title BEGINSWITH %@", prefix)).firstMatch
    }

    /// The state line while recording: **Recording · <title> · 23:14** (not **Recording stopped**).
    func recordingLine(in menu: XCUIElement) -> XCUIElement {
        menu.menuItems.matching(NSPredicate(format: "title == 'Recording' OR title BEGINSWITH 'Recording · '")).firstMatch
    }

    /// The menu is built when it opens and does not follow a recording that starts while it is open.
    func expectRecordingLine(file: StaticString = #filePath, line: UInt = #line) {
        let deadline = Date().addingTimeInterval(30)
        var recording = recordingLine(in: openMenu(timeout: 10, file: file, line: line))
        while true {
            let wait = deadline.timeIntervalSinceNow
            if wait <= 0 { break }
            if recording.waitForExistence(timeout: min(2, wait)) { return }
            closeMenu()
            let remaining = deadline.timeIntervalSinceNow
            if remaining <= 0 { break }
            recording = recordingLine(in: openMenu(timeout: min(10, remaining), file: file, line: line))
        }
        XCTAssertTrue(recording.waitForExistence(timeout: 2), "the menu shows no Recording line", file: file, line: line)
    }

    func assertItems(_ titles: [String], in menu: XCUIElement, file: StaticString = #filePath, line: UInt = #line) {
        for t in titles {
            XCTAssertTrue(item(t, in: menu).exists, "menu item “\(t)” is missing", file: file, line: line)
        }
    }

    /// Starts a capture with **Start Recording** and waits until the menu reads Recording.
    func startRecording(file: StaticString = #filePath, line: UInt = #line) {
        item("Start Recording", in: openMenu(file: file, line: line)).click()
        XCTAssertTrue(recordingLine(in: openMenu(file: file, line: line)).waitForExistence(timeout: 10),
                      "Start Recording did not start a capture", file: file, line: line)
    }

    /// The key macOS draws next to a menu item of the open status menu (AXMenuItemCmdChar), or nil when the item
    /// shows none. XCUITest does not expose the attribute, and the runner is not trusted for accessibility (a direct
    /// AXUIElement read fails with kAXErrorAPIDisabled), so it is read through XCUITest's own accessibility interface.
    // shortcut: private XCUIAutomation API (XCUIDevice.accessibilityInterface, XCElementSnapshot.accessibilityElement);
    // switch to a public one if XCUITest ever exposes key equivalents.
    func keyOf(_ title: String, file: StaticString = #filePath, line: UInt = #line) -> String? {
        typealias Attributes = @convention(c) (AnyObject, Selector, AnyObject, NSArray, UnsafeMutablePointer<NSError?>?) -> NSDictionary?
        let item = statusItem.menus.firstMatch.menuItems[title]
        guard let snapshot = try? item.snapshot() as AnyObject, let element = snapshot.value(forKey: "accessibilityElement"),
              let interface = (XCUIDevice.shared as NSObject).value(forKey: "accessibilityInterface") as? NSObject
        else { XCTFail("menu item “\(title)” has no accessibility element", file: file, line: line); return nil }
        let selector = NSSelectorFromString("attributesForElement:attributes:error:")
        let read = unsafeBitCast(interface.method(for: selector), to: Attributes.self)
        var error: NSError?
        let attributes = read(interface, selector, element as AnyObject, ["AXMenuItemCmdChar"], &error)
        XCTAssertNil(error, "could not read the key of “\(title)”", file: file, line: line)
        let key = attributes?["AXMenuItemCmdChar"] as? String
        return key?.isEmpty == false ? key : nil
    }

    /// Opens Calls (⌘3) and selects the call with this title.
    func openCall(_ title: String, file: StaticString = #filePath, line: UInt = #line) {
        // The page takes keys once it has loaded: right after launch ⌘3 can reach an empty web view.
        XCTAssertTrue(app.groups["Sidebar"].waitForExistence(timeout: 10), "the main window did not load", file: file, line: line)
        app.typeKey("3", modifierFlags: .command)
        let row = app.staticTexts[title].firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 5), "no call “\(title)” in the library", file: file, line: line)
        row.click()
    }

    /// A window of the app with this title (the main window is “Noter”).
    func window(_ title: String) -> XCUIElement { app.windows[title] }

    /// Some macOS runners expose web headings as AXHeading while XCTest classifies them as StaticText;
    /// inspecting the window's accessibility snapshot avoids that type mismatch while still checking the rendered label.
    func accessibilityTreeContains(_ label: String, in window: XCUIElement) -> Bool {
        window.debugDescription.contains(label)
    }

    /// The call window: a non-activating panel, which the accessibility tree lists as a dialog, not a window.
    var callWindow: XCUIElement { app.dialogs.matching(NSPredicate(format: "label != %@", "Record this call?")).firstMatch }

    /// WebKit exposes the card-key announcement as the value of a static text element.
    var pinnedCardTwoAnnouncement: XCUIElement {
        callWindow.staticTexts.matching(NSPredicate(format: "value BEGINSWITH %@", "Pinned card 2: Who owns")).firstMatch
    }

    /// Start the live call with a fixed clock for its card and Undo deadlines.
    func openCallScreenWithCardTwo(file: StaticString = #filePath, line: UInt = #line) -> XCUIElement {
        app.launchEnvironment["NOTER_TEST_CLOCK"] = "fixed"
        launch()
        let main = window("Noter")
        XCTAssertTrue(main.waitForExistence(timeout: 5), file: file, line: line)
        app.typeKey("w", modifierFlags: .command)
        XCTAssertTrue(waitUntil(5) { !main.isHittable }, "the main window is hidden", file: file, line: line)
        press("n")
        XCTAssertTrue(callWindow.buttons["Hide"].waitForExistence(timeout: 30), "the call panel loaded", file: file, line: line)
        let title = "Who owns the acceptance criteria for the reconnect handling?"
        let card = callWindow.descendants(matching: .any).matching(NSPredicate(
            format: "label == %@ OR (label BEGINSWITH %@ AND label ENDSWITH %@)", title, "Ask from Product manager", title
        )).firstMatch
        let more = callWindow.buttons.matching(NSPredicate(format: "label MATCHES '[0-9]+ more'")).firstMatch
        XCTAssertTrue(waitUntil(30) { card.exists || more.exists }, "the panel shows no card stack: \(callWindow.debugDescription)", file: file, line: line)
        if !card.exists { clickKeepingFocus(more) }
        XCTAssertTrue(card.waitForExistence(timeout: 5), "the panel shows the fixture's second card", file: file, line: line)
        return card
    }

    /// The native alert containers (sheets or unparented dialogs) that have a **Cancel** button. Querying these
    /// containers lets tests count alerts without counting unrelated app buttons that share the same label.
    var alerts: XCUIElementQuery {
        let sheetOrDialog = NSPredicate(format: "elementType == %d OR elementType == %d",
                                        XCUIElement.ElementType.sheet.rawValue, XCUIElement.ElementType.dialog.rawValue)
        return app.descendants(matching: .any).matching(sheetOrDialog)
            .containing(NSPredicate(format: "title == 'Cancel' OR label == 'Cancel'"))
    }

    var alert: XCUIElement { alerts.firstMatch }

    /// The record prompt: a panel titled Noter around the group “Record this call?”.
    var recordPrompt: XCUIElement { app.dialogs.containing(NSPredicate(format: "label == 'Record this call?'")).firstMatch }

    /// Clicks `element` as a user clicks the menu bar: XCUITest activates the app whose element it clicks, so the
    /// click goes through `other`, which stays in front unless Noter itself takes focus.
    func clickKeepingFocus(_ element: XCUIElement) {
        let (at, origin) = (element.frame, other.frame.origin)
        other.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: at.midX - origin.x, dy: at.midY - origin.y)).click()
    }

    /// A global hotkey, typed while `other` is in front so it reaches Noter as a global shortcut.
    func hotkey(_ key: String) { other.typeKey(key, modifierFlags: [.control, .option, .command]) }

    /// The file `press` writes a chord to; the app (NOTER_TEST_HOTKEY_FILE) removes it when it takes the chord.
    private func hotkeyFile(in home: URL) -> URL { home.appendingPathComponent("noter-test-hotkey") }

    /// The same hotkey, pressed through the app's test hook instead of typed: typing goes through Finder and waits for
    /// it to be idle (about 10 s a key). The app takes the chord from the file and runs it like a registered global
    /// shortcut; `hotkey` keeps one typed test of the delivery itself. Like a typed chord, it is pressed with the other
    /// app in front (typing activates it): Noter's windows leave its accessibility tree only once the app is no longer
    /// frontmost. It returns once the app has taken the chord, so a press the app never saw fails here, not later.
    func press(_ key: String, file: StaticString = #filePath, line: UInt = #line) {
        if other.state != .runningForeground { other.activate() }
        guard let home else { return XCTFail("the app has no temp folder", file: file, line: line) }
        let trigger = hotkeyFile(in: home)
        XCTAssertNoThrow(try "Ctrl+Alt+Super+\(key.uppercased())".write(to: trigger, atomically: true, encoding: .utf8),
                         file: file, line: line)
        XCTAssertTrue(waitUntil(5) { !FileManager.default.fileExists(atPath: trigger.path) },
                      "the app did not take the hotkey ⌃⌥⌘\(key.uppercased())", file: file, line: line)
    }
}
