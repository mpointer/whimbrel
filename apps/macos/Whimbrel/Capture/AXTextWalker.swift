import ApplicationServices
import Foundation

/// FR-CAP-1: walks the Accessibility tree of a window to collect its visible text.
enum AXTextWalker {
    struct Extraction {
        var text: String
        var url: String?
        /// The page address of a browser whose page content is skipped. Used only to check
        /// site exclusions; never stored.
        var exclusionURL: String? = nil
        /// A part of the window could not be read, or was past the limits. In a browser it may be the page, with the address.
        var incomplete = false
        /// The page itself gave no address. One found later may belong to a frame inside it.
        var pageAddressUnread = false

        /// In a browser, whether the page may be an excluded site: it gave no address, or none was found and something could
        /// not be read.
        /// Such a window is not read at all, not even its selection or its picture.
        func mayBeExcludedSite(in bundleId: String) -> Bool {
            (pageAddressUnread || (incomplete && url == nil && exclusionURL == nil))
                && BrowserMeetingCheck.knownBrowserBundleIDs.contains(bundleId)
        }
    }

    static func extract(from window: AXUIElement, maxNodes: Int = 400, maxDepth: Int = 40, skipWebAreas: Bool = false) -> Extraction {
        var collected: [String] = []
        var foundURL: String?
        var checkURL: String?
        var visited = 0
        var incomplete = false
        var pageAddressUnread = false
        walk(window, depth: 0, maxDepth: maxDepth, visited: &visited, maxNodes: maxNodes, skipWebAreas: skipWebAreas, collected: &collected, url: &foundURL, checkURL: &checkURL, incomplete: &incomplete, pageAddressUnread: &pageAddressUnread)
        return Extraction(text: collected.joined(separator: "\n"), url: foundURL, exclusionURL: checkURL, incomplete: incomplete,
                          pageAddressUnread: pageAddressUnread)
    }

    /// Password fields never, and a Chromium browser's page content and URL: its tree is on
    /// only for meeting detection, and must not widen what screen memory reads.
    static func skips(role: String?, subrole: String?, skipWebAreas: Bool) -> Bool {
        subrole == kAXSecureTextFieldSubrole || (skipWebAreas && role == "AXWebArea")
    }

    /// "Show password" turns a password field into an ordinary text field, so the secure subrole
    /// is gone while the password is readable (#1554). Its label or identifier still names it.
    /// Only fields a person can type in: a "Forgot password?" link is ordinary text.
    /// Still missed: a shown field whose label and identifiers do not say what it is.
    static func isPasswordField(role: String?, subrole: String?, names: () -> [String]) -> Bool {
        if subrole == kAXSecureTextFieldSubrole { return true }
        guard let role, editableRoles.contains(role) else { return false }
        return names().contains(where: namesPassword)
    }

    /// Yes too when what decides it could not be read: what can't be ruled out is never read, as text or in a picture.
    static func isPasswordField(_ element: AXUIElement) -> Bool {
        checkPasswordField(element) { attribute($1, of: $0) } ?? true
    }

    /// nil when it could not be checked.
    static func checkPasswordField<Element>(_ element: Element, read: (Element, String) -> (value: CFTypeRef?, error: AXError)) -> Bool? {
        var allAnswered = true
        func value(_ name: String, of element: Element) -> CFTypeRef? {
            let (value, error) = read(element, name)
            if !answered(error) { allAnswered = false }
            return value
        }
        let isPassword = isPasswordField(role: value(kAXRoleAttribute, of: element) as? String,
                                         subrole: value(kAXSubroleAttribute, of: element) as? String) {
            var names = [kAXTitleAttribute, kAXDescriptionAttribute, kAXPlaceholderValueAttribute,
                         kAXIdentifierAttribute, "AXDOMIdentifier"].compactMap { value($0, of: element) as? String }
            if let labelRef = value(kAXTitleUIElementAttribute, of: element), CFGetTypeID(labelRef) == AXUIElementGetTypeID(),
               let label = labelRef as? Element {
                names += [kAXValueAttribute, kAXTitleAttribute, kAXDescriptionAttribute].compactMap { value($0, of: label) as? String }
            }
            return names
        }
        return isPassword ? true : allAnswered ? false : nil
    }

    private static func attribute(_ name: String, of element: AXUIElement) -> (value: CFTypeRef?, error: AXError) {
        var value: CFTypeRef?
        let error = AXUIElementCopyAttributeValue(element, name as CFString, &value)
        return (error == .success ? value : nil, error)
    }

    /// Whether an attribute was read or is known not to be there. After any other error (no answer in time, an element
    /// that is gone) a password field can't be ruled out.
    static func answered(_ error: AXError) -> Bool {
        switch error {
        case .success, .noValue, .attributeUnsupported, .notImplemented: return true
        default: return false
        }
    }

    /// Whether the window's picture may be read. A shown password is plain text there, so this looks
    /// through the whole window, web pages included, and says no when it finds a password field or
    /// could not look everywhere.
    static func allowsOCR(of window: AXUIElement, maxNodes: Int = 2000, maxDepth: Int = 200) -> Bool {
        isClear(window, maxNodes: maxNodes, maxDepth: maxDepth,
                isPassword: { isPasswordField($0) },
                children: { element in
                    let (value, error) = attribute(kAXChildrenAttribute, of: element)
                    return answered(error) ? value as? [AXUIElement] ?? [] : nil
                })
    }

    /// True only when every node was visited and none is a password field. `children` returns nil
    /// when they could not be read.
    static func isClear<Node>(_ root: Node, maxNodes: Int, maxDepth: Int,
                              isPassword: (Node) -> Bool, children: (Node) -> [Node]?) -> Bool {
        var pending = [(node: root, depth: 0)]
        var visited = 0
        while let (node, depth) = pending.popLast() {
            visited += 1
            guard visited <= maxNodes, depth < maxDepth, !isPassword(node), let next = children(node) else { return false }
            pending += next.map { ($0, depth + 1) }
        }
        return true
    }

    private static let editableRoles: Set<String> = [kAXTextFieldRole, kAXTextAreaRole, kAXComboBoxRole]

    /// Found anywhere in a name, so "newPassword2" counts. No accents: names are folded.
    private static let passwordParts = ["password", "passwd", "pwd", "passcode", "passphrase", "passwort", "kennwort",
                                        "contrasena", "motdepasse", "palavrapasse"]
    /// Only as whole words: "senha" is also inside the Portuguese "desenhar", and "pass" in "compass".
    /// The same rules as `core/memory/src/password_field.rs`: change both together.
    private static let passwordWords: Set<String> = ["pass", "senha", "senhas", "passworter", "kennworter"]

    static func namesPassword(_ name: String) -> Bool {
        // "novaSenha" is two words.
        let words = name.replacingOccurrences(of: "(\\p{Ll})(\\p{Lu})", with: "$1 $2", options: .regularExpression)
            .folding(options: [.caseInsensitive, .diacriticInsensitive], locale: nil)
            .split { !$0.isLetter }.map(String.init)
        let joined = words.joined()
        return passwordParts.contains(where: joined.contains) || !passwordWords.isDisjoint(with: words)
    }

    private static func walk(
        _ element: AXUIElement,
        depth: Int,
        maxDepth: Int,
        visited: inout Int,
        maxNodes: Int,
        skipWebAreas: Bool,
        collected: inout [String],
        url: inout String?,
        checkURL: inout String?,
        incomplete: inout Bool,
        pageAddressUnread: inout Bool
    ) {
        guard depth < maxDepth, visited < maxNodes else {
            incomplete = true
            return
        }
        visited += 1

        // Read once: a second read could answer differently, and hide a page whose address was never asked for.
        let roleRead = attribute(kAXRoleAttribute, of: element)
        let role = roleRead.value as? String
        if skipWebAreas, checkURL == nil {
            // After a page without an address only the address bar counts: another web area may be a side panel.
            if role == "AXWebArea", !pageAddressUnread {
                checkURL = urlAttribute(element)
                if checkURL == nil { pageAddressUnread = true }
            } else if role == "AXTextField" {
                checkURL = addressBarURL(description: stringAttribute(element, kAXDescriptionAttribute),
                                         value: stringAttribute(element, kAXValueAttribute))
                if checkURL != nil { pageAddressUnread = false }
            }
        }
        // Before the check below, so that a page that is left out still gives its address.
        if !skipWebAreas, url == nil, role == "AXWebArea" {
            url = urlAttribute(element)
            if url == nil { pageAddressUnread = true }
        }
        guard let isPassword = checkPasswordField(element, read: { $1 == kAXRoleAttribute ? roleRead : attribute($1, of: $0) }) else {
            incomplete = true
            return
        }
        if isPassword { return }
        if skips(role: role, subrole: stringAttribute(element, kAXSubroleAttribute), skipWebAreas: skipWebAreas) { return }

        if let value = stringAttribute(element, kAXValueAttribute), !value.isEmpty {
            collected.append(value)
        } else if let description = stringAttribute(element, kAXDescriptionAttribute), !description.isEmpty {
            collected.append(description)
        }

        let (childrenRef, childrenError) = attribute(kAXChildrenAttribute, of: element)
        if !answered(childrenError) { incomplete = true }
        guard let children = childrenRef as? [AXUIElement] else { return }

        for child in children {
            if visited >= maxNodes {
                incomplete = true
                return
            }
            walk(child, depth: depth + 1, maxDepth: maxDepth, visited: &visited, maxNodes: maxNodes, skipWebAreas: skipWebAreas, collected: &collected, url: &url, checkURL: &checkURL, incomplete: &incomplete, pageAddressUnread: &pageAddressUnread)
        }
    }

    /// A Chromium address bar's text as a URL for the exclusion check. The bar drops the
    /// scheme ("mail.google.com/mail"), so one is added.
    // ponytail: matches the English "Address and search bar" label; other UI languages fall
    // back to the page's URL, which is only readable while the browser's tree is on.
    static func addressBarURL(description: String?, value: String?) -> String? {
        guard description?.lowercased().contains("address") == true,
              let value = value?.trimmingCharacters(in: .whitespaces), !value.isEmpty, !value.contains(" ")
        else { return nil }
        return value.contains("://") ? value : "https://" + value
    }

    /// Not `private` — `BrowserMeetingCheck` reuses this exact attribute-reading
    /// pattern for a narrower, differently-scoped AX check (frontmost browser's Meet
    /// tab, not full text extraction).
    static func stringAttribute(_ element: AXUIElement, _ attribute: String) -> String? {
        var value: CFTypeRef?
        guard AXUIElementCopyAttributeValue(element, attribute as CFString, &value) == .success else { return nil }
        return value as? String
    }

    static func urlAttribute(_ element: AXUIElement) -> String? {
        var value: CFTypeRef?
        guard AXUIElementCopyAttributeValue(element, "AXURL" as CFString, &value) == .success, let value else { return nil }
        if let url = value as? URL { return url.absoluteString }
        if CFGetTypeID(value) == CFURLGetTypeID() {
            return (value as! CFURL as URL).absoluteString
        }
        return nil
    }

    static func frame(of element: AXUIElement) -> CGRect? {
        var positionRef: CFTypeRef?
        var sizeRef: CFTypeRef?
        guard AXUIElementCopyAttributeValue(element, kAXPositionAttribute as CFString, &positionRef) == .success,
              AXUIElementCopyAttributeValue(element, kAXSizeAttribute as CFString, &sizeRef) == .success else {
            return nil
        }
        var position = CGPoint.zero
        var size = CGSize.zero
        if let positionValue = positionRef, CFGetTypeID(positionValue) == AXValueGetTypeID() {
            AXValueGetValue((positionValue as! AXValue), .cgPoint, &position)
        }
        if let sizeValue = sizeRef, CFGetTypeID(sizeValue) == AXValueGetTypeID() {
            AXValueGetValue((sizeValue as! AXValue), .cgSize, &size)
        }
        return CGRect(origin: position, size: size)
    }
}
