pub const REFUSED: &str = "open_scheme_refused: use an HTTP or HTTPS link or a mailto draft";
pub const INVALID: &str = "open_invalid_url: check the address and encode spaces as %20";

fn scheme(name: &str) -> Option<&str> {
    let (s, _) = name.split_once(':')?;
    let ok = s.len() > 1
        && s.starts_with(|c: char| c.is_ascii_alphabetic())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c));
    ok.then_some(s)
}

pub fn is_link(name: &str) -> bool {
    scheme(name.trim()).is_some()
}

fn unquote(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = b.get(i + 1..i + 3).filter(|h| h.iter().all(u8::is_ascii_hexdigit))?;
            out.push(u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

pub fn link_error(name: &str) -> Option<&'static str> {
    let name = name.trim();
    let scheme = scheme(name)?.to_ascii_lowercase();
    if !["http", "https", "mailto"].contains(&scheme.as_str()) {
        return Some(REFUSED);
    }
    let rest = &name[scheme.len() + 1..];
    let invisible = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
    };
    let printable = unquote(name).is_some_and(|t| !t.contains(invisible));
    if !printable || name.contains(|c: char| c.is_whitespace() || "\\\"<>".contains(c)) {
        return Some(INVALID);
    }
    let ok = if scheme == "mailto" {
        mail_ok(rest)
    } else {
        rest.strip_prefix("//").is_some_and(host_ok)
    };
    (!ok).then_some(INVALID)
}

fn mail_ok(rest: &str) -> bool {
    let (address, query) = rest.split_once('?').unwrap_or((rest, ""));
    let address_ok = address.split_once('@').is_some_and(|(user, host)| {
        !user.is_empty()
            && !user.contains(['/', ':', ',', ';', '&', '%'])
            && !host.is_empty()
            && host.chars().all(|c| c.is_alphanumeric() || "_.-".contains(c))
    });
    let fields_ok = query.is_empty()
        || query.split('&').all(|f| {
            f.split_once('=')
                .is_some_and(|(k, _)| ["subject", "body"].contains(&k.to_ascii_lowercase().as_str()))
        });
    address_ok && fields_ok && !rest.contains('#')
}

fn host_ok(rest: &str) -> bool {
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains(['@', '%']) {
        return false;
    }
    let (host, port) = match authority.strip_prefix('[') {
        Some(v6) => match v6.split_once(']') {
            Some((h, "")) if h.parse::<std::net::Ipv6Addr>().is_ok() => (h, None),
            Some((h, p)) if h.parse::<std::net::Ipv6Addr>().is_ok() && p.starts_with(':') => (h, Some(&p[1..])),
            _ => return false,
        },
        None => match authority.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        },
    };
    let port_ok = port.is_none_or(|p| p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok_and(|p| p > 0));
    !host.is_empty() && port_ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_python_rules() {
        for ok in [
            "Notepad",
            "Downloads",
            "https://example.com",
            "HTTP://example.com:8080/a?b=c#d",
            "http://[::1]:80/",
            "https://example.com/caf%C3%A9",
            "mailto:a.b@example.com?subject=Hi%20there&body=x",
        ] {
            assert_eq!(link_error(ok), None, "{ok}");
        }
        assert_eq!(link_error(r"C:\Users\me"), None);
        for refused in ["file:///C:/x", "javascript:alert(1)", "ms-settings:", "ftp://a"] {
            assert_eq!(link_error(refused), Some(REFUSED), "{refused}");
        }
        for bad in [
            "https://",
            "https:example.com",
            "https://user@example.com",
            "https://example.com:0",
            "https://example.com:",
            "https://example.com:99999",
            "https://example.com/a b",
            "https://example.com/%zz",
            "https://example.com/%0a",
            "https://example.com/\"x",
            "mailto://a@b.c",
            "mailto:a@b.c?attach=x",
            "mailto:a@b.c,d@e.f",
            "mailto:a@b.c#x",
        ] {
            assert_eq!(link_error(bad), Some(INVALID), "{bad}");
        }
    }
}
