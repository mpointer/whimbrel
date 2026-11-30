//! Sites never captured: the Mac's `CaptureExclusions` domain rules, for Windows.
//!
//! The list is synced with the Mac under the same settings key (`captureExclusions.excludedDomains`): lowercase
//! hosts, each matching itself and its subdomains. On Windows the page address comes from UI Automation
//! (`uia::Uia::page_address`). Unlike the Mac, a browser window whose address cannot be read is skipped while the
//! list has anything in it (Mike, 2026-11-30): an excluded site never slips through a browser that hides its address.
//!
//! Pure, with no `windows::` imports, so the rules are tested anywhere.

/// "Example.com/path", "https://example.com", " example.com " all become "example.com". Nothing without a dot or
/// with spaces inside is a domain. Same steps as the Mac's `CaptureExclusions.normalizedDomain`.
pub fn normalized_domain(raw: &str) -> Option<String> {
    let mut s = raw.trim().to_lowercase();
    if let Some(i) = s.find("://") {
        s = s[i + 3..].to_string();
    }
    if let Some(i) = s.find('/') {
        s.truncate(i);
    }
    if let Some(i) = s.rfind('@') {
        s = s[i + 1..].to_string();
    }
    if let Some(i) = s.find(':') {
        s.truncate(i);
    }
    let s = s.trim_matches('.').to_string();
    (!s.is_empty() && s.contains('.') && !s.contains(char::is_whitespace)).then_some(s)
}

/// Each entry normalized, invalid ones dropped, sorted, without repeats.
pub fn normalized_list(raw: &[String]) -> Vec<String> {
    let mut out: Vec<String> = raw.iter().filter_map(|d| normalized_domain(d)).collect();
    out.sort();
    out.dedup();
    out
}

/// The lowercase host of a URL with a scheme (`https://mail.google.com/x` → `mail.google.com`), or `None` for one
/// with no host (`file:///C:/notes.txt`) or text that is not a URL.
pub fn host_of(url: &str) -> Option<String> {
    let url = url.trim();
    let rest = &url[url.find("://")? + 3..];
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("");
    let host = if let Some(inner) = host_port.strip_prefix('[') {
        // An IPv6 literal: never a listed domain, but still a host.
        inner.split(']').next().unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    let host = host.trim_end_matches('.').to_lowercase();
    (!host.is_empty()).then_some(host)
}

/// The address bar's text as a URL. Browsers drop the scheme there ("mail.google.com/mail"), so one is added, as
/// the Mac's `AXTextWalker.addressBarURL` does. Text with a space is a search being typed, not an address.
pub fn address_bar_url(value: &str) -> Option<String> {
    let v = value.trim();
    if v.is_empty() || v.contains(char::is_whitespace) {
        return None;
    }
    Some(if v.contains("://") { v.to_string() } else { format!("https://{v}") })
}

/// True when `host` is `domain` or a subdomain of it.
pub fn host_matches(host: &str, domain: &str) -> bool {
    host == domain || host.strip_suffix(domain).is_some_and(|rest| rest.ends_with('.'))
}

/// True when `url`'s host is a listed domain or a subdomain of one. A URL with no host is never excluded.
pub fn url_is_excluded(url: &str, domains: &[String]) -> bool {
    host_of(url).is_some_and(|host| domains.iter().any(|d| host_matches(&host, d)))
}

/// What to do with a window, given the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiteCheck {
    /// Read it: not a browser, an empty list, or a page on no listed site.
    Allow,
    /// A page on a listed site: nothing is read or saved.
    Excluded,
    /// A browser whose page address could not be read while the list has entries: skipped, so nothing on a listed
    /// site can get through.
    AddressUnknown,
}

impl SiteCheck {
    pub fn skips(self) -> bool {
        self != SiteCheck::Allow
    }
}

/// The rule. `addresses` are every page address the window shows (each page and frame Document, a side panel, the
/// address bar): a window is excluded when ANY of them is on a listed site, so a page behind an unlisted side panel
/// still counts. No address at all is [`SiteCheck::AddressUnknown`]. Only looked up for a browser with a non-empty
/// list; see [`needs_address`].
pub fn check(is_browser: bool, domains: &[String], addresses: &[String]) -> SiteCheck {
    if !needs_address(is_browser, domains) {
        return SiteCheck::Allow;
    }
    if addresses.is_empty() {
        SiteCheck::AddressUnknown
    } else if addresses.iter().any(|url| url_is_excluded(url, domains)) {
        SiteCheck::Excluded
    } else {
        SiteCheck::Allow
    }
}

/// Whether a window's page address is worth looking up: only a browser, and only while the list has entries, so
/// nobody else pays for the lookup.
pub fn needs_address(is_browser: bool, domains: &[String]) -> bool {
    is_browser && !domains.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(d: &[&str]) -> Vec<String> {
        d.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn typed_domains_are_normalized_as_the_mac_does() {
        assert_eq!(normalized_domain("Example.com/path").as_deref(), Some("example.com"));
        assert_eq!(normalized_domain("https://example.com").as_deref(), Some("example.com"));
        assert_eq!(normalized_domain("  example.com  ").as_deref(), Some("example.com"));
        assert_eq!(normalized_domain("user@mail.example.com:8443").as_deref(), Some("mail.example.com"));
        assert_eq!(normalized_domain(".example.com.").as_deref(), Some("example.com"));
        assert_eq!(normalized_domain("localhost"), None, "no dot, no domain");
        assert_eq!(normalized_domain("bank of america.com"), None);
        assert_eq!(normalized_domain(""), None);
    }

    #[test]
    fn a_list_is_normalized_sorted_and_deduplicated() {
        assert_eq!(normalized_list(&list(&["B.com", "a.com", "https://b.com/x", "nope"])), list(&["a.com", "b.com"]));
    }

    #[test]
    fn hosts_come_from_urls_with_a_scheme() {
        assert_eq!(host_of("https://Mail.Google.com/mail/u/0").as_deref(), Some("mail.google.com"));
        assert_eq!(host_of("https://user:pw@bank.example.com:443/?q=1#x").as_deref(), Some("bank.example.com"));
        assert_eq!(host_of("http://example.com.").as_deref(), Some("example.com"));
        assert_eq!(host_of("https://[::1]:8080/").as_deref(), Some("::1"));
        assert_eq!(host_of("file:///C:/notes.txt"), None);
        assert_eq!(host_of("mail.google.com"), None, "no scheme: not a URL");
    }

    #[test]
    fn the_address_bar_gets_a_scheme_and_a_search_is_not_an_address() {
        assert_eq!(address_bar_url("mail.google.com/mail").as_deref(), Some("https://mail.google.com/mail"));
        assert_eq!(address_bar_url("http://intranet.corp/x").as_deref(), Some("http://intranet.corp/x"));
        assert_eq!(address_bar_url("how to bake bread"), None);
        assert_eq!(address_bar_url("  "), None);
    }

    #[test]
    fn a_domain_matches_itself_and_its_subdomains_only() {
        assert!(host_matches("example.com", "example.com"));
        assert!(host_matches("mail.example.com", "example.com"));
        assert!(!host_matches("notexample.com", "example.com"));
        assert!(!host_matches("example.com.evil.net", "example.com"));
        assert!(url_is_excluded("https://a.b.example.com/x", &list(&["example.com"])));
        assert!(!url_is_excluded("file:///C:/example.com.txt", &list(&["example.com"])));
    }

    #[test]
    fn only_a_browser_with_a_list_is_checked() {
        let sites = list(&["bank.com"]);
        assert_eq!(check(false, &sites, &[]), SiteCheck::Allow, "not a browser");
        assert_eq!(check(true, &[], &[]), SiteCheck::Allow, "an empty list");
        assert!(!needs_address(false, &sites) && !needs_address(true, &[]) && needs_address(true, &sites));
    }

    #[test]
    fn a_listed_page_is_excluded_and_an_unknown_address_is_skipped() {
        let sites = list(&["bank.com"]);
        assert_eq!(check(true, &sites, &list(&["https://online.bank.com/login"])), SiteCheck::Excluded);
        assert_eq!(check(true, &sites, &list(&["https://news.example.org/"])), SiteCheck::Allow);
        assert_eq!(check(true, &sites, &list(&["edge://settings"])), SiteCheck::Allow, "a browser page on no listed site");
        assert_eq!(check(true, &sites, &[]), SiteCheck::AddressUnknown);
        // A side panel or docked tool ahead of the page must not hide it.
        assert_eq!(check(true, &sites, &list(&["edge://side-panel", "https://bank.com/acct"])), SiteCheck::Excluded);
        assert!(SiteCheck::AddressUnknown.skips() && SiteCheck::Excluded.skips() && !SiteCheck::Allow.skips());
    }
}
